use std::collections::{HashMap, HashSet};

use gpui::{AppContext, Context, Entity, Subscription, Window};
use minicode_app_client::rules::workspace_tabs::{
    FilePaneTab, files_in_workspace_tabs, is_session_changes_tab, new_session_changes_tab,
    same_project_path,
};

use super::{Workspace, decks};
use crate::scope::unscoped;
use minicode_source_control::session_changes::{SessionChangesDiff, SessionChangesEvent};

#[derive(Default)]
pub struct SessionChangesTabs {
    views: HashMap<String, (Entity<SessionChangesDiff>, Subscription)>,
}

fn focus_of(file: &FilePaneTab) -> Option<String> {
    (!same_project_path(&file.path, &file.cwd)).then(|| file.path.clone())
}

impl Workspace {
    pub(super) fn open_session_changes(
        &mut self,
        cwd: &str,
        path: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self
            .decks
            .active_session()
            .and_then(|row_id| self.sessions.rows().find(|row| row.id == row_id))
            .cloned()
        else {
            return;
        };
        let file = new_session_changes_tab(decks::new_id(), cwd, &row.id, path, Some(&row.cwd));
        self.decks.open_file(file, false);
        self.show_active(window, cx);
    }

    pub(super) fn sync_session_changes_tabs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = files_in_workspace_tabs(self.decks.tabs())
            .into_iter()
            .map(|file| file.id.clone())
            .collect::<HashSet<_>>();
        self.session_changes_tabs
            .views
            .retain(|id, _| open.contains(id));
        let Some(file) = self
            .decks
            .active_file()
            .filter(|file| is_session_changes_tab(file))
            .cloned()
        else {
            return;
        };
        let Some(source) = file.session_changes.clone() else {
            return;
        };
        if let Some((view, _)) = self.session_changes_tabs.views.get(&file.id) {
            view.update(cx, |view, cx| view.set_focus(focus_of(&file), cx));
            return;
        }
        let Some(row) = self
            .sessions
            .rows()
            .find(|row| row.id == source.session_id)
            .cloned()
        else {
            return;
        };
        let (env, session_id) = unscoped(&row.id);
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return;
        };
        let focus = focus_of(&file);
        let view =
            cx.new(|cx| SessionChangesDiff::new(machine, file.cwd.clone(), session_id, focus, cx));
        let events = cx.subscribe_in(&view, window, |workspace, _, event, window, cx| {
            let SessionChangesEvent::Comment(text) = event;
            workspace.add_to_chat(text, window, cx);
        });
        self.session_changes_tabs
            .views
            .insert(file.id, (view, events));
    }

    pub(super) fn session_changes_view(&self) -> Option<Entity<SessionChangesDiff>> {
        self.decks
            .active_file()
            .and_then(|file| self.session_changes_tabs.views.get(&file.id))
            .map(|(view, _)| view.clone())
    }

    pub(super) fn sync_review_lock(&self, cx: &mut Context<Self>) {
        let Some(view) = &self.open else {
            return;
        };
        let row_id = view.read(cx).row_id().to_owned();
        let review = view.read(cx).review().clone();
        let cwd = review.read(cx).cwd().to_owned();
        let locked = !cwd.is_empty()
            && self.sessions.rows().any(|row| {
                row.id != row_id
                    && super::is_session_busy(row, false)
                    && same_project_path(&row.cwd, &cwd)
            });
        review.update(cx, |review, cx| review.set_undo_locked(locked, cx));
    }
}
