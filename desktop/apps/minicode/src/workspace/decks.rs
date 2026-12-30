use std::collections::HashSet;

use crate::scope::unscoped;
use minicode_files::tree::rebase_path;

use minicode_app_client::rules::editor_preflight::is_equal_or_inside;
use minicode_app_client::rules::workspace_tabs::{
    FilePaneTab, LoadedSession, TabSession, TabVisitHistory, WorkspaceTab, WorkspaceTabClosePlan,
    focused_file_tab, insert_tab_beside_active, is_filesystem_tab, new_editor_workspace_tab,
    new_tab, open_agent_tab, open_workspace_file, pin_editor_file, plan_workspace_tab_close,
    preview_workspace_file, releasable_session_ids, reset_tab_to_session,
};

fn drop_open_files(mut tab: WorkspaceTab, drop: impl Fn(&str) -> bool) -> Option<WorkspaceTab> {
    let mut focused = tab.focused_id.clone();
    let mut panes = Vec::new();
    for mut pane in std::mem::take(&mut tab.editor_panes) {
        pane.files
            .retain(|file| !is_filesystem_tab(file) || !drop(&file.path));
        if pane.files.is_empty() {
            if tab.content_id == pane.id {
                return None;
            }
            if focused == pane.id {
                focused = tab.content_id.clone();
            }
            continue;
        }
        if !pane.files.iter().any(|file| file.id == pane.active_file_id) {
            pane.active_file_id = pane.files[0].id.clone();
        }
        panes.push(pane);
    }
    tab.focused_id = focused;
    tab.editor_panes = panes;
    Some(tab)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decks {
    tabs: Vec<WorkspaceTab>,
    active: Option<String>,
    visits: Option<TabVisitHistory>,
    reservations: Vec<minicode_connection::minicode_protocol::worktrees::WorktreeReservation>,
    refused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closed {
    Kept,
    Closed { released: Vec<String> },
}

impl Decks {
    pub fn set_reservations(
        &mut self,
        rows: Vec<minicode_connection::minicode_protocol::worktrees::WorktreeReservation>,
    ) {
        self.reservations = rows;
    }

    pub fn take_refused(&mut self) -> bool {
        std::mem::take(&mut self.refused)
    }

    pub fn restore_reservations(
        &mut self,
        rows: &[minicode_connection::minicode_protocol::worktrees::WorktreeReservation],
        dirty: &HashSet<String>,
    ) {
        self.tabs = minicode_app_client::rules::worktree_reservations::close_reserved_files(
            &self.tabs,
            rows,
            |file| dirty.contains(&file.id),
        );
        if !self
            .tabs
            .iter()
            .any(|tab| Some(&tab.id) == self.active.as_ref())
        {
            self.active = self.tabs.first().map(|tab| tab.id.clone());
        }
        self.prune_visits();
    }

    pub fn restored(tabs: Vec<WorkspaceTab>, active: Option<String>) -> Decks {
        let active = active
            .filter(|id| tabs.iter().any(|tab| &tab.id == id))
            .or_else(|| tabs.first().map(|tab| tab.id.clone()));
        Decks {
            visits: active.as_deref().map(TabVisitHistory::new),
            tabs,
            active,
            reservations: Vec::new(),
            refused: false,
        }
    }

    pub fn tabs(&self) -> &[WorkspaceTab] {
        &self.tabs
    }

    pub fn active_id(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn set_overview_open(&mut self, id: &str, open: bool) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.overview_open = open;
        }
    }

    pub fn active(&self) -> Option<&WorkspaceTab> {
        let id = self.active.as_deref()?;
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn tab(&self, id: &str) -> Option<&WorkspaceTab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn active_session(&self) -> Option<&str> {
        let tab = self.active()?;
        tab.editor_panes
            .iter()
            .all(|pane| pane.id != tab.content_id)
            .then_some(tab.content_id.as_str())
    }

    pub fn active_file(&self) -> Option<&FilePaneTab> {
        focused_file_tab(self.active()?)
    }

    pub fn shown_sessions(&self) -> HashSet<&str> {
        self.tabs
            .iter()
            .flat_map(|tab| [tab.content_id.as_str(), tab.focused_id.as_str()])
            .collect()
    }

    pub fn can_back(&self) -> bool {
        self.visits.as_ref().is_some_and(TabVisitHistory::can_back)
    }

    pub fn can_forward(&self) -> bool {
        self.visits
            .as_ref()
            .is_some_and(TabVisitHistory::can_forward)
    }

    pub fn select(&mut self, id: &str) -> bool {
        if !self.tabs.iter().any(|tab| tab.id == id) {
            return false;
        }
        self.active = Some(id.to_owned());
        self.visits = Some(match &self.visits {
            Some(visits) => visits.record(id),
            None => TabVisitHistory::new(id),
        });
        true
    }

    pub fn back(&mut self) -> bool {
        self.step(TabVisitHistory::back)
    }

    pub fn forward(&mut self) -> bool {
        self.step(TabVisitHistory::forward)
    }

    fn step(&mut self, step: fn(&TabVisitHistory) -> Option<TabVisitHistory>) -> bool {
        let Some(next) = self.visits.as_ref().and_then(step) else {
            return false;
        };
        self.active = Some(next.current.clone());
        self.visits = Some(next);
        true
    }

    fn prune_visits(&mut self) {
        let open = self.tabs.iter().map(|tab| tab.id.as_str()).collect();
        let active = self.active.clone().unwrap_or_default();
        self.visits = self
            .visits
            .as_ref()
            .map(|visits| visits.prune(&open, &active));
    }

    pub fn open_clicked_session(&mut self, session_id: &str) -> String {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.content_id == session_id) {
            let id = tab.id.clone();
            self.select(&id);
            return id;
        }
        let active = self.active.as_deref();
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| Some(tab.id.as_str()) == active && tab.editor_panes.is_empty())
        {
            *tab = WorkspaceTab {
                agent: true,
                ..reset_tab_to_session(tab, session_id)
            };
            return tab.id.clone();
        }
        self.open_agent(session_id)
    }

    pub fn open_agent(&mut self, session_id: &str) -> String {
        let opened = open_agent_tab(&self.tabs, new_id(), session_id);
        let id = opened.tab.id.clone();
        if opened.created {
            self.tabs.push(opened.tab);
        }
        self.select(&id);
        id
    }

    pub fn open_draft(&mut self, shell: &str) -> String {
        let opened = open_agent_tab(&self.tabs, new_id(), shell);
        let id = opened.tab.id.clone();
        if opened.created {
            let active = self.active.clone();
            self.tabs = insert_tab_beside_active(
                std::mem::take(&mut self.tabs),
                opened.tab,
                active.as_deref(),
            );
        }
        self.select(&id);
        id
    }

    pub fn focus_project_pane(&mut self, tab_id: &str, pane_id: &str) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
            && (tab.content_id == pane_id || tab.editor_panes.iter().any(|pane| pane.id == pane_id))
        {
            tab.focused_id = pane_id.to_owned();
            self.select(tab_id);
        }
    }

    pub fn move_beside(&mut self, id: &str, anchor: Option<&str>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let tab = self.tabs.remove(index);
        self.tabs = insert_tab_beside_active(std::mem::take(&mut self.tabs), tab, anchor);
    }

    pub fn open_file(&mut self, file: FilePaneTab, pin: bool) -> String {
        let file = FilePaneTab {
            preview: !pin,
            ..file
        };
        let created = new_editor_workspace_tab(new_id(), new_id(), file.clone());
        let active = self.active.clone();
        let opened = open_workspace_file(
            &self.tabs,
            &file,
            created,
            |tabs, tab| insert_tab_beside_active(tabs, tab, active.as_deref()),
            pin,
        );
        if minicode_app_client::rules::worktree_reservations::reserved_tab_open(
            &self.tabs,
            &opened.tabs,
            &self.reservations,
        )
        .is_some()
        {
            self.refused = true;
            return self.active.clone().unwrap_or_default();
        }
        self.tabs = opened.tabs;
        self.select(&opened.tab_id);
        opened.tab_id
    }

    pub fn pin(&mut self, file_id: &str) -> bool {
        let mut pinned = false;
        for tab in &mut self.tabs {
            if let Some(next) = pin_editor_file(tab, file_id) {
                *tab = next;
                pinned = true;
            }
        }
        pinned
    }

    pub fn preview_file_id(&self, tab_id: &str) -> Option<&str> {
        preview_workspace_file(self.tab(tab_id)?).map(|file| file.id.as_str())
    }

    pub fn close(
        &mut self,
        id: &str,
        loaded: &[LoadedSession],
        held: impl Fn(&str) -> bool,
    ) -> Closed {
        let next = match plan_workspace_tab_close(&self.tabs, id) {
            WorkspaceTabClosePlan::Keep => return Closed::Kept,
            WorkspaceTabClosePlan::Close { next_active_tab_id } => next_active_tab_id,
        };
        self.tabs.retain(|tab| tab.id != id);
        if self.active.as_deref() == Some(id) {
            self.active = next.or_else(|| self.tabs.first().map(|tab| tab.id.clone()));
        }
        self.prune_visits();
        Closed::Closed {
            released: releasable_session_ids(&self.tabs, loaded, held),
        }
    }

    pub fn discard_draft(&mut self, id: &str) {
        let index = self.tabs.iter().position(|tab| tab.id == id);
        self.tabs.retain(|tab| tab.id != id);
        if self.active.as_deref() == Some(id) {
            self.active = index
                .and_then(|index| {
                    self.tabs
                        .get(index.saturating_sub(1))
                        .or_else(|| self.tabs.first())
                })
                .map(|tab| tab.id.clone());
        }
        self.prune_visits();
    }

    pub fn set_order(&mut self, keys: &[impl AsRef<str>]) {
        let mut seen = HashSet::new();
        let mut ordered = keys
            .iter()
            .filter_map(|key| {
                let key = key.as_ref();
                if !seen.insert(key.to_owned()) {
                    return None;
                }
                self.tabs.iter().find(|tab| tab.id == key).cloned()
            })
            .collect::<Vec<_>>()
            .into_iter();
        for tab in &mut self.tabs {
            if seen.contains(&tab.id) {
                *tab = ordered.next().expect("a tab for each reordered slot");
            }
        }
    }

    pub(super) fn archive_project(
        &mut self,
        path: &str,
        sessions: &[TabSession],
        loaded: &[LoadedSession],
        held: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let removed = minicode_app_client::rules::workspace_tabs::filter_tabs_for_project(
            &self.tabs, sessions, path,
        )
        .into_iter()
        .map(|tab| tab.id.clone())
        .collect::<HashSet<_>>();
        self.tabs.retain(|tab| !removed.contains(&tab.id));
        if self.active.as_ref().is_some_and(|id| removed.contains(id)) {
            self.active = self.tabs.first().map(|tab| tab.id.clone());
        }
        self.prune_visits();
        releasable_session_ids(&self.tabs, loaded, held)
    }

    pub fn reorder(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
    }

    pub fn remap_files(&mut self, from: &str, to: &str) {
        for file in self
            .tabs
            .iter_mut()
            .flat_map(|tab| &mut tab.editor_panes)
            .flat_map(|pane| &mut pane.files)
            .filter(|file| is_filesystem_tab(file))
        {
            file.path = rebase_path(&file.path, from, to);
        }
    }

    pub fn drop_files(&mut self, path: &str) {
        let tabs = std::mem::take(&mut self.tabs);
        self.tabs = tabs
            .into_iter()
            .filter_map(|tab| drop_open_files(tab, |file| is_equal_or_inside(file, path)))
            .collect();
        if !self
            .active
            .as_deref()
            .is_some_and(|id| self.tabs.iter().any(|tab| tab.id == id))
        {
            self.active = self.tabs.first().map(|tab| tab.id.clone());
        }
        self.prune_visits();
    }

    pub fn known(self, sessions: &HashSet<&str>) -> Decks {
        let tabs = self
            .tabs
            .into_iter()
            .filter(|tab| {
                sessions.contains(tab.content_id.as_str())
                    || unscoped(&tab.content_id).0.is_some()
                    || tab
                        .editor_panes
                        .iter()
                        .any(|pane| pane.id == tab.content_id)
            })
            .collect();
        Decks::restored(tabs, self.active)
    }

    pub fn retarget_session(&mut self, from: &str, to: &str) {
        for tab in self.tabs.iter_mut().filter(|tab| tab.content_id == from) {
            tab.content_id = to.to_owned();
            if tab.focused_id == from {
                tab.focused_id = to.to_owned();
            }
        }
    }

    pub fn replace_session(&mut self, from: &str, to: &str) {
        for tab in self.tabs.iter_mut().filter(|tab| tab.content_id == from) {
            *tab = reset_tab_to_session(tab, to);
        }
    }

    pub fn session_tab(&self, session_id: &str) -> Option<&WorkspaceTab> {
        self.tabs.iter().find(|tab| tab.content_id == session_id)
    }

    pub fn first_tab(session_id: &str) -> Decks {
        let tab = new_tab(new_id(), session_id);
        let id = tab.id.clone();
        Decks::restored(vec![tab], Some(id))
    }
}
