use super::*;
use crate::window::TitlebarDrag;
use crate::workspace::Workspace;

impl SettingsView {
    pub(crate) fn set_history(&mut self, workspace: gpui::WeakEntity<Workspace>) {
        self.history = Some(workspace);
    }

    pub(super) fn render_history(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workspace = self
            .history
            .as_ref()
            .and_then(|workspace| workspace.upgrade());
        let (back, forward) = workspace.as_ref().map_or((false, false), |workspace| {
            let workspace = workspace.read(cx);
            (workspace.can_rail_back(), workspace.can_rail_forward())
        });
        div()
            .h(px(crate::nav::HEADER_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .pr(px(6.))
            .titlebar_drag()
            .when(cfg!(debug_assertions), |row| {
                row.child(crate::nav::dev_badge(theme(cx)))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .outside_titlebar_drag()
                    .children(crate::nav::visit_buttons_for(
                        self.history.clone(),
                        back,
                        forward,
                        cx,
                    )),
            )
    }
}
