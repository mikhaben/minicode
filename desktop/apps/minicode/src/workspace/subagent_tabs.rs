use std::collections::{HashMap, HashSet};

use gpui::{AppContext, Context, Entity, Subscription, Window};
use minicode_app_client::rules::workspace_tabs::{
    SubagentTabSource, files_in_workspace_tabs, is_subagent_tab, new_subagent_tab,
};

use super::{Workspace, decks};
use crate::scope::unscoped;
use crate::subagent_tab::{OpenSubagent, SubagentTab, SubagentTabEvent};

#[derive(Default)]
pub struct SubagentTabs {
    views: HashMap<String, (Entity<SubagentTab>, Subscription)>,
}

impl Workspace {
    pub(super) fn open_subagent(
        &mut self,
        opened: &OpenSubagent,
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
        let (env, session_id) = unscoped(&row.id);
        let source = SubagentTabSource {
            session_id,
            block_id: opened.block_id.clone(),
            agent_id: opened.agent_id.clone(),
            title: opened.title.clone(),
            env,
        };
        self.decks
            .open_file(new_subagent_tab(decks::new_id(), source, &row.cwd), false);
        self.show_active(window, cx);
    }

    pub(super) fn sync_subagent_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = files_in_workspace_tabs(self.decks.tabs())
            .into_iter()
            .map(|file| file.id.clone())
            .collect::<HashSet<_>>();
        self.subagent_tabs.views.retain(|id, _| open.contains(id));
        let Some(file) = self
            .decks
            .active_file()
            .filter(|file| is_subagent_tab(file))
            .cloned()
        else {
            return;
        };
        let Some(source) = file.subagent.clone() else {
            return;
        };
        if self.subagent_tabs.views.contains_key(&file.id) {
            return;
        }
        let Some(machine) = self.machine_of(source.env.as_deref()) else {
            return;
        };
        let view = cx.new(|cx| SubagentTab::new(source, machine, window, cx));
        let cwd = file.cwd.clone();
        let events =
            cx.subscribe_in(
                &view,
                window,
                move |workspace, _, event, window, cx| match event {
                    SubagentTabEvent::OpenFile(path) => {
                        workspace.open_code_path(path, cwd.clone(), window, cx)
                    }
                    SubagentTabEvent::FileActionFailed(failure) => {
                        workspace.show_file_action_failure((**failure).clone(), cx)
                    }
                },
            );
        self.subagent_tabs.views.insert(file.id, (view, events));
    }

    pub(super) fn subagent_tab_view(&self) -> Option<Entity<SubagentTab>> {
        self.decks
            .active_file()
            .and_then(|file| self.subagent_tabs.views.get(&file.id))
            .map(|(view, _)| view.clone())
    }
}
