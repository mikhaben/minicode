use gpui::PromptLevel;
use minicode_app_client::rules::workspace_tabs::{
    WorkspaceTab, files_in_workspace_tabs, is_filesystem_tab,
};

use super::*;
use crate::workspace::session_menu::{DISCARD_NO, DISCARD_YES};

pub const CLOSE_TAB_UNSAVED: &str = "Close this tab with unsaved files?";
pub const CLOSE_TABS_UNSAVED: &str = "Close these tabs with unsaved files?";

impl Workspace {
    pub fn close_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_asking(vec![id.to_owned()], CLOSE_TAB_UNSAVED, window, cx);
    }

    pub(super) fn close_tabs(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_asking(ids, CLOSE_TABS_UNSAVED, window, cx);
    }

    pub(super) fn tabs_unsaved(&self, ids: &[String], cx: &gpui::App) -> bool {
        let tabs: Vec<WorkspaceTab> = self
            .decks
            .tabs()
            .iter()
            .filter(|tab| ids.contains(&tab.id))
            .cloned()
            .collect();
        files_in_workspace_tabs(&tabs)
            .into_iter()
            .any(|file| is_filesystem_tab(file) && self.file_dirty(&file.id, cx))
    }

    fn close_asking(
        &mut self,
        ids: Vec<String>,
        question: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_menu = None;
        if !self.tabs_unsaved(&ids, cx) {
            self.close_tabs_now(ids, window, cx);
            return;
        }
        cx.notify();
        let answer = window.prompt(
            PromptLevel::Warning,
            "Minicode",
            Some(question),
            &[DISCARD_YES, DISCARD_NO],
            cx,
        );
        cx.spawn_in(window, async move |workspace, cx| {
            if answer.await == Ok(0) {
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        workspace.close_tabs_now(ids, window, cx)
                    })
                    .ok();
            }
        })
        .detach();
    }

    pub(super) fn close_tabs_now(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for id in ids {
            self.close_tab_now(&id, window, cx);
        }
    }

    pub(super) fn close_tab_now(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_menu = None;
        if let Some(shell) = self.decks.tab(id).map(|tab| tab.content_id.clone())
            && self
                .new_sessions
                .get(&shell)
                .is_some_and(|(draft, _)| !draft.read(cx).is_busy())
        {
            self.decks.discard_draft(id);
            self.new_sessions.remove(&shell);
            self.show_active(window, cx);
            return;
        }
        let loaded = self.loaded_sessions(cx);
        let held = self.held(cx);
        match self
            .decks
            .close(id, &loaded, |row_id| held.contains(row_id))
        {
            Closed::Kept => self.clear_tab(id, window, cx),
            Closed::Closed { released } => {
                self.drop_views(released, cx);
                self.show_active(window, cx);
            }
        }
    }

    pub(super) fn focused_dock_terminal(&self, window: &Window, cx: &gpui::App) -> Option<String> {
        let terminals = self.terminals.read(cx);
        terminals.shown()?;
        terminals
            .dock()?
            .pane
            .files
            .iter()
            .find(|file| {
                terminals
                    .pane(&file.id)
                    .is_some_and(|pane| pane.focus_handle(cx).contains_focused(window, cx))
            })
            .map(|file| file.id.clone())
    }
}
