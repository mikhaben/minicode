use std::collections::HashMap;

use super::super::paths::path_key;
use super::{TabSession, WorkspaceTab, same_project_path};

pub type ProjectReturnMemory = Vec<(String, String)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectReturnDecision {
    Keep,
    Activate { tab_id: String, pane_id: String },
    ReuseBlank { session_id: String },
    Create,
}

pub fn plan_project_return(
    memory: &ProjectReturnMemory,
    tabs: &[WorkspaceTab],
    sessions: &[TabSession],
    active_tab_id: &str,
    project_path: &str,
    blank: impl Fn(&str) -> bool,
) -> ProjectReturnDecision {
    let target = path_key(project_path);
    let panes = pane_projects(tabs, sessions);
    let belongs = |id: &str| panes.get(id).is_some_and(|project| project == target);
    let active = tabs.iter().find(|tab| tab.id == active_tab_id);
    if active.is_some_and(|tab| belongs(&tab.focused_id)) {
        return ProjectReturnDecision::Keep;
    }
    if let Some(id) = memory_get(memory, target).filter(|id| belongs(id))
        && let Some(tab) = tabs
            .iter()
            .find(|tab| tab.content_id == id || tab.editor_panes.iter().any(|pane| pane.id == id))
    {
        return ProjectReturnDecision::Activate {
            tab_id: tab.id.clone(),
            pane_id: id.to_owned(),
        };
    }
    for tab in tabs {
        if let Some(id) = std::iter::once(&tab.content_id)
            .chain(tab.editor_panes.iter().map(|pane| &pane.id))
            .find(|id| belongs(id))
        {
            return ProjectReturnDecision::Activate {
                tab_id: tab.id.clone(),
                pane_id: id.clone(),
            };
        }
    }
    if let Some(tab) = active.filter(|tab| blank(&tab.focused_id)) {
        return ProjectReturnDecision::ReuseBlank {
            session_id: tab.focused_id.clone(),
        };
    }
    ProjectReturnDecision::Create
}

fn memory_get<'a>(memory: &'a ProjectReturnMemory, project: &str) -> Option<&'a str> {
    memory
        .iter()
        .find(|(key, _)| key == project)
        .map(|(_, id)| id.as_str())
}

pub(super) fn memory_set(memory: &mut ProjectReturnMemory, project: &str, id: &str) {
    match memory.iter_mut().find(|(key, _)| key == project) {
        Some(entry) => id.clone_into(&mut entry.1),
        None => memory.push((project.to_owned(), id.to_owned())),
    }
}

fn pane_projects(tabs: &[WorkspaceTab], sessions: &[TabSession]) -> HashMap<String, String> {
    let cwd_by_session: HashMap<&str, &str> = sessions
        .iter()
        .map(|session| (session.id.as_str(), session.cwd.as_str()))
        .collect();
    let mut result = HashMap::new();
    for tab in tabs {
        if let Some(cwd) = cwd_by_session
            .get(tab.content_id.as_str())
            .filter(|cwd| !cwd.is_empty() && **cwd != "~")
        {
            result.insert(tab.content_id.clone(), path_key(cwd).to_owned());
        }
        for pane in &tab.editor_panes {
            if let Some(active) = pane
                .files
                .iter()
                .find(|file| file.id == pane.active_file_id)
                .filter(|file| file.cwd != "~")
            {
                result.insert(
                    pane.id.clone(),
                    path_key(active.project_cwd.as_deref().unwrap_or(&active.cwd)).to_owned(),
                );
            }
        }
    }
    result
}

pub fn reconcile_project_return(
    memory: &ProjectReturnMemory,
    tabs: &[WorkspaceTab],
    sessions: &[TabSession],
    active_tab_id: &str,
) -> ProjectReturnMemory {
    let by_pane = pane_projects(tabs, sessions);
    let by_tab: HashMap<&str, &str> = tabs
        .iter()
        .map(|tab| (tab.id.as_str(), tab.focused_id.as_str()))
        .collect();
    let mut next = ProjectReturnMemory::new();
    for (project, saved) in memory {
        if by_pane.get(saved) == Some(project) {
            memory_set(&mut next, project, saved);
            continue;
        }
        let Some(focused) = by_tab.get(saved.as_str()) else {
            continue;
        };
        if by_pane
            .get(*focused)
            .is_some_and(|owner| same_project_path(owner, project))
        {
            memory_set(&mut next, project, focused);
        }
    }
    let active = tabs
        .iter()
        .find(|tab| tab.id == active_tab_id)
        .map(|tab| tab.focused_id.as_str())
        .filter(|id| !id.is_empty());
    if let Some((pane, project)) =
        active.and_then(|pane| by_pane.get(pane).map(|project| (pane, project)))
    {
        memory_set(&mut next, project, pane);
    }
    next
}

pub fn normalize_workspace_tabs(
    tabs: Vec<WorkspaceTab>,
    sessions: &[TabSession],
    active_tab_id: &str,
    project_cwd: &str,
    memory: &ProjectReturnMemory,
) -> Vec<WorkspaceTab> {
    let by_id: HashMap<&str, &TabSession> = sessions
        .iter()
        .map(|session| (session.id.as_str(), session))
        .collect();
    let deck = |tab: &WorkspaceTab| -> Option<(String, String)> {
        if !tab.editor_panes.is_empty() || tab.agent {
            return None;
        }
        Some(match by_id.get(tab.content_id.as_str()) {
            Some(session) => (
                path_key(&session.cwd).to_owned(),
                path_key(session.worktree_cwd.as_deref().unwrap_or(&session.cwd)).to_owned(),
            ),
            None => (
                path_key(project_cwd).to_owned(),
                path_key(project_cwd).to_owned(),
            ),
        })
    };
    let mut winners: HashMap<(String, String), usize> = HashMap::new();
    for (index, tab) in tabs.iter().enumerate() {
        let Some(key) = deck(tab) else { continue };
        let remembered = by_id
            .get(tab.content_id.as_str())
            .is_some_and(|session| memory_get(memory, path_key(&session.cwd)) == Some(&session.id));
        let winner = winners.get(&key).map(|winner| tabs[*winner].id.as_str());
        if winner.is_none()
            || tab.id == active_tab_id
            || (remembered && winner != Some(active_tab_id))
        {
            winners.insert(key, index);
        }
    }
    tabs.iter()
        .enumerate()
        .filter(|(index, tab)| deck(tab).is_none_or(|key| winners.get(&key) == Some(index)))
        .map(|(_, tab)| tab.clone())
        .collect()
}
