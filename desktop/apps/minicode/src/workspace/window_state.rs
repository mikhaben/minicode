use gpui::{Context, Window};

use super::Workspace;
use crate::window::state::{KEY, stored_with};

impl Workspace {
    pub fn persist_window(
        &mut self,
        label: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.persist_decks(cx)?;
        let bounds = window.window_bounds();
        Ok(self
            .settings
            .update(KEY, |text| stored_with(text, label, bounds))?)
    }

    pub fn attach_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        self.window_hooks = vec![
            cx.on_focus_lost(window, |workspace, window, cx| {
                window.focus(&workspace.focus, cx)
            }),
            cx.observe_window_activation(window, |workspace, window, cx| {
                if window.is_window_active() {
                    crate::window::activated(window.window_handle(), cx);
                    crate::source_control::resource::resume_all(cx);
                    workspace.toolbar.refresh(cx);
                } else {
                    workspace.menu_bar.window_blurred();
                }
            }),
        ];
        let escape_stop = self.escape_stop_hooks(window, cx);
        self.window_hooks.extend(escape_stop);
    }

    pub(super) fn has_unsaved_files(&self, cx: &gpui::App) -> bool {
        self.editors
            .values()
            .any(|(pane, _)| pane.read(cx).is_dirty(cx))
    }
}
