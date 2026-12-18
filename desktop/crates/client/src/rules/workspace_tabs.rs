use std::collections::HashSet;

use minicode_protocol::artifacts::ArtifactKind;
use serde::{Deserialize, Serialize};

use super::paths::path_key;
use super::terminal_tabs::default_terminal_title;

mod dock;
mod project_return;
mod snapshot;
mod visits;

pub use dock::{DOCK_VIEWPORT, DockSide, ProjectTerminalDock, clamp_dock_size};
pub use project_return::{
    ProjectReturnDecision, ProjectReturnMemory, normalize_workspace_tabs, plan_project_return,
    reconcile_project_return,
};
pub use snapshot::{
    HOST_HARNESSES, ProjectReturnTarget, RUNTIME_MODES, SnapshotDefaults, StubBackend,
    WorkspaceSessionStub, WorkspaceSnapshot, collect_workspace_snapshot, parse_workspace_snapshot,
};
pub use visits::{
    MAX_VISIT_STACK, TabVisitHistory, adjacent_item_id, should_handle_list_navigation,
};

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitTabSource {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionChangesSource {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactTabSource {
    pub id: String,
    pub title: String,
    pub kind: ArtifactKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentTabSource {
    pub session_id: String,
    pub block_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Staged,
    Unstaged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendTerminal {
    pub terminal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePaneTab {
    pub id: String,
    pub path: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactTabSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<SubagentTabSource>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub review: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub changes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_kind: Option<ChangeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_changes: Option<SessionChangesSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitTabSource>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_terminal: Option<BackendTerminal>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub terminal_detached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub preview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorPane {
    pub id: String,
    pub files: Vec<FilePaneTab>,
    pub active_file_id: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceTabKind {
    #[default]
    Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTab {
    #[serde(default, skip_serializing_if = "is_false")]
    pub overview_open: bool,
    #[serde(default)]
    pub kind: WorkspaceTabKind,
    pub id: String,
    pub content_id: String,
    pub focused_id: String,
    pub editor_panes: Vec<EditorPane>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_open: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_focused: Option<bool>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub agent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabSession {
    pub id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_cwd: Option<String>,
}

pub fn session_work_cwd(session: &TabSession) -> &str {
    session
        .worktree_cwd
        .as_deref()
        .filter(|cwd| !cwd.is_empty())
        .unwrap_or(&session.cwd)
}

pub fn same_project_path(a: &str, b: &str) -> bool {
    path_key(a) == path_key(b)
}

pub fn new_tab(id: String, session_id: &str) -> WorkspaceTab {
    WorkspaceTab {
        overview_open: false,
        kind: WorkspaceTabKind::Session,
        id,
        content_id: session_id.to_owned(),
        focused_id: session_id.to_owned(),
        editor_panes: Vec::new(),
        diff_open: None,
        diff_focused: None,
        agent: false,
    }
}

pub struct OpenedAgentTab {
    pub tab: WorkspaceTab,
    pub created: bool,
}

pub fn open_agent_tab(tabs: &[WorkspaceTab], id: String, session_id: &str) -> OpenedAgentTab {
    match tabs.iter().find(|tab| tab.content_id == session_id) {
        Some(shown) => OpenedAgentTab {
            tab: shown.clone(),
            created: false,
        },
        None => OpenedAgentTab {
            tab: WorkspaceTab {
                agent: true,
                ..new_tab(id, session_id)
            },
            created: true,
        },
    }
}

pub fn reset_tab_to_session(tab: &WorkspaceTab, session_id: &str) -> WorkspaceTab {
    WorkspaceTab {
        content_id: session_id.to_owned(),
        focused_id: session_id.to_owned(),
        editor_panes: Vec::new(),
        diff_open: Some(false),
        diff_focused: Some(false),
        ..tab.clone()
    }
}

fn distinct_project(project_cwd: Option<&str>, cwd: &str) -> Option<String> {
    project_cwd
        .filter(|project| !project.is_empty() && *project != cwd)
        .map(str::to_owned)
}

pub fn new_file_tab(
    id: String,
    path: &str,
    cwd: &str,
    review: bool,
    change_kind: Option<ChangeKind>,
    project_cwd: Option<&str>,
) -> FilePaneTab {
    FilePaneTab {
        id,
        path: path.to_owned(),
        cwd: cwd.to_owned(),
        project_cwd: distinct_project(project_cwd, cwd),
        review,
        change_kind,
        ..FilePaneTab::default()
    }
}

fn focus_or_cwd(focus: Option<&str>, cwd: &str) -> String {
    focus
        .filter(|path| !path.is_empty())
        .unwrap_or(cwd)
        .to_owned()
}

pub fn new_changes_tab(
    id: String,
    cwd: &str,
    focus_path: Option<&str>,
    focus_kind: Option<ChangeKind>,
    project_cwd: Option<&str>,
) -> FilePaneTab {
    FilePaneTab {
        id,
        path: focus_or_cwd(focus_path, cwd),
        cwd: cwd.to_owned(),
        project_cwd: distinct_project(project_cwd, cwd),
        review: true,
        changes: true,
        change_kind: focus_kind,
        ..FilePaneTab::default()
    }
}

pub fn new_session_changes_tab(
    id: String,
    cwd: &str,
    session_id: &str,
    focus_path: Option<&str>,
    project_cwd: Option<&str>,
) -> FilePaneTab {
    FilePaneTab {
        id,
        path: focus_or_cwd(focus_path, cwd),
        cwd: cwd.to_owned(),
        project_cwd: distinct_project(project_cwd, cwd),
        review: true,
        session_changes: Some(SessionChangesSource {
            session_id: session_id.to_owned(),
        }),
        ..FilePaneTab::default()
    }
}

pub fn new_commit_tab(
    id: String,
    cwd: &str,
    commit: CommitTabSource,
    project_cwd: Option<&str>,
) -> FilePaneTab {
    FilePaneTab {
        id,
        path: format!("commit:{}", commit.sha),
        cwd: cwd.to_owned(),
        project_cwd: distinct_project(project_cwd, cwd),
        commit: Some(commit),
        ..FilePaneTab::default()
    }
}

pub fn new_artifact_tab(id: String, artifact: ArtifactTabSource, cwd: &str) -> FilePaneTab {
    FilePaneTab {
        id,
        path: format!("artifact:{}", artifact.id),
        cwd: cwd.to_owned(),
        artifact: Some(ArtifactTabSource {
            env: artifact.env.filter(|env| !env.is_empty()),
            ..artifact
        }),
        ..FilePaneTab::default()
    }
}

pub fn new_subagent_tab(id: String, subagent: SubagentTabSource, cwd: &str) -> FilePaneTab {
    let agent_id = subagent.agent_id.filter(|agent| !agent.is_empty());
    let path = match &agent_id {
        Some(agent) => format!(
            "subagent:{}:{}:{agent}",
            subagent.session_id, subagent.block_id
        ),
        None => format!("subagent:{}:{}", subagent.session_id, subagent.block_id),
    };
    FilePaneTab {
        id,
        path,
        cwd: cwd.to_owned(),
        subagent: Some(SubagentTabSource {
            agent_id,
            env: subagent.env.filter(|env| !env.is_empty()),
            ..subagent
        }),
        ..FilePaneTab::default()
    }
}

pub fn new_editor_pane(id: String, file: FilePaneTab) -> EditorPane {
    EditorPane {
        id,
        active_file_id: file.id.clone(),
        files: vec![file],
    }
}

pub fn new_editor_workspace_tab(
    tab_id: String,
    pane_id: String,
    file: FilePaneTab,
) -> WorkspaceTab {
    let pane = new_editor_pane(pane_id, file);
    WorkspaceTab {
        kind: WorkspaceTabKind::Session,
        id: tab_id,
        content_id: pane.id.clone(),
        focused_id: pane.id.clone(),
        editor_panes: vec![pane],
        overview_open: false,
        diff_open: None,
        diff_focused: None,
        agent: false,
    }
}

pub fn new_terminal_file(
    id: String,
    cwd: &str,
    title: Option<&str>,
    project_cwd: Option<&str>,
) -> FilePaneTab {
    FilePaneTab {
        id,
        path: title.map_or_else(|| default_terminal_title(cwd).to_owned(), str::to_owned),
        cwd: cwd.to_owned(),
        project_cwd: distinct_project(project_cwd, cwd),
        terminal: true,
        ..FilePaneTab::default()
    }
}

pub fn next_terminal_title_from_files<'a>(
    files: impl IntoIterator<Item = &'a FilePaneTab>,
    cwd: &str,
) -> String {
    let base = default_terminal_title(cwd);
    let taken: HashSet<&str> = files
        .into_iter()
        .filter(|file| file.terminal)
        .map(|file| file.path.as_str())
        .collect();
    if !taken.contains(base) {
        return base.to_owned();
    }
    (2..)
        .map(|index| format!("{base} {index}"))
        .find(|title| !taken.contains(title.as_str()))
        .unwrap_or_default()
}

pub fn preview_workspace_file(tab: &WorkspaceTab) -> Option<&FilePaneTab> {
    let pane = tab.editor_panes.first()?;
    if tab.content_id != pane.id || tab.editor_panes.len() != 1 || pane.files.len() != 1 {
        return None;
    }
    pane.files.first().filter(|file| file.preview)
}

pub fn is_artifact_tab(file: &FilePaneTab) -> bool {
    file.artifact.is_some()
}

pub fn is_subagent_tab(file: &FilePaneTab) -> bool {
    file.subagent.is_some()
}

pub fn is_commit_tab(file: &FilePaneTab) -> bool {
    file.commit.is_some()
}

pub fn is_terminal_tab(file: &FilePaneTab) -> bool {
    file.terminal
}

pub fn is_virtual_document_tab(file: &FilePaneTab) -> bool {
    is_commit_tab(file) || is_artifact_tab(file) || is_subagent_tab(file)
}

pub fn is_filesystem_tab(file: &FilePaneTab) -> bool {
    !is_terminal_tab(file) && !is_virtual_document_tab(file) && file.session_changes.is_none()
}

pub fn is_review_tab(file: &FilePaneTab) -> bool {
    file.review && !is_virtual_document_tab(file)
}

pub fn is_changes_tab(file: &FilePaneTab) -> bool {
    file.changes && is_review_tab(file)
}

pub fn is_session_changes_tab(file: &FilePaneTab) -> bool {
    file.session_changes.is_some() && is_review_tab(file)
}

pub fn is_previewable_tab(file: &FilePaneTab) -> bool {
    !file.terminal && !file.changes && file.subagent.is_none()
}

pub fn focused_file_tab(tab: &WorkspaceTab) -> Option<&FilePaneTab> {
    let pane = tab
        .editor_panes
        .iter()
        .find(|pane| pane.id == tab.focused_id)?;
    pane.files
        .iter()
        .find(|file| file.id == pane.active_file_id)
}

pub fn files_in_workspace_tabs(tabs: &[WorkspaceTab]) -> Vec<&FilePaneTab> {
    tabs.iter()
        .flat_map(|tab| tab.editor_panes.iter().flat_map(|pane| pane.files.iter()))
        .collect()
}

pub fn editor_tab_key(file: &FilePaneTab) -> String {
    if file.terminal {
        return format!("terminal:{}", file.id);
    }
    if let Some(artifact) = &file.artifact {
        return format!(
            "artifact:{}:{}",
            artifact.env.as_deref().unwrap_or(""),
            artifact.id
        );
    }
    if let Some(subagent) = &file.subagent {
        let agent = subagent
            .agent_id
            .as_deref()
            .filter(|agent| !agent.is_empty())
            .map(|agent| format!(":{agent}"))
            .unwrap_or_default();
        return format!(
            "subagent:{}:{}:{}{agent}",
            subagent.env.as_deref().unwrap_or(""),
            subagent.session_id,
            subagent.block_id
        );
    }
    if let Some(commit) = &file.commit {
        return format!("commit:{}:{}", file.cwd, commit.sha);
    }
    if let Some(changes) = &file.session_changes {
        return format!("session-changes:{}:{}", file.cwd, changes.session_id);
    }
    if file.changes {
        return format!("changes:{}", file.cwd);
    }
    if file.review {
        format!("review:{}", file.path)
    } else {
        format!("file:{}", file.path)
    }
}

fn without_preview(file: FilePaneTab) -> FilePaneTab {
    FilePaneTab {
        preview: false,
        ..file
    }
}

pub struct OpenedFile {
    pub tabs: Vec<WorkspaceTab>,
    pub tab_id: String,
    pub pane_id: Option<String>,
}

pub fn open_workspace_file(
    tabs: &[WorkspaceTab],
    file: &FilePaneTab,
    created: WorkspaceTab,
    insert: impl FnOnce(Vec<WorkspaceTab>, WorkspaceTab) -> Vec<WorkspaceTab>,
    pin: bool,
) -> OpenedFile {
    let key = editor_tab_key(file);
    let project = path_key(file.project_cwd.as_deref().unwrap_or(&file.cwd));
    let worktree = path_key(&file.cwd);
    let existing = tabs.iter().find_map(|tab| {
        tab.editor_panes
            .iter()
            .find(|pane| pane.files.iter().any(|open| editor_tab_key(open) == key))
            .map(|pane| (tab, pane))
    });
    let hit = existing.map(|(tab, _)| tab).or_else(|| {
        if pin || !is_previewable_tab(file) {
            return None;
        }
        tabs.iter().find(|tab| {
            preview_workspace_file(tab).is_some_and(|open| {
                path_key(open.project_cwd.as_deref().unwrap_or(&open.cwd)) == project
                    && path_key(&open.cwd) == worktree
            })
        })
    });
    let Some(hit) = hit else {
        let tab_id = created.id.clone();
        return OpenedFile {
            tabs: insert(tabs.to_vec(), created),
            tab_id,
            pane_id: None,
        };
    };
    let pane_id = existing
        .map(|(_, pane)| pane.id.clone())
        .or_else(|| hit.editor_panes.first().map(|pane| pane.id.clone()));
    let tabs = tabs
        .iter()
        .map(|tab| {
            if tab.id != hit.id {
                return tab.clone();
            }
            WorkspaceTab {
                focused_id: tab
                    .editor_panes
                    .first()
                    .map_or_else(String::new, |pane| pane.id.clone()),
                editor_panes: tab
                    .editor_panes
                    .iter()
                    .map(|pane| replace_pane_file(pane, file, &key, pin))
                    .collect(),
                ..tab.clone()
            }
        })
        .collect();
    OpenedFile {
        tabs,
        tab_id: hit.id.clone(),
        pane_id,
    }
}

fn replace_pane_file(pane: &EditorPane, file: &FilePaneTab, key: &str, pin: bool) -> EditorPane {
    let open = pane.files.first();
    let same = open.is_some_and(|open| editor_tab_key(open) == key);
    let updated = match open.filter(|_| same) {
        Some(open) => {
            let mut updated = open.clone();
            if file.changes || file.session_changes.is_some() {
                updated.path.clone_from(&file.path);
            }
            if file.review {
                updated.change_kind = file.change_kind;
            }
            updated
        }
        None => file.clone(),
    };
    let item = if pin || !is_previewable_tab(&updated) {
        without_preview(updated)
    } else if same {
        updated
    } else {
        FilePaneTab {
            preview: true,
            ..updated
        }
    };
    EditorPane {
        id: pane.id.clone(),
        active_file_id: item.id.clone(),
        files: vec![item],
    }
}

pub fn pin_editor_file(tab: &WorkspaceTab, file_id: &str) -> Option<WorkspaceTab> {
    let pinned = tab.editor_panes.iter().any(|pane| {
        pane.files
            .iter()
            .find(|file| file.id == file_id)
            .is_some_and(|file| file.preview)
    });
    pinned.then(|| WorkspaceTab {
        editor_panes: tab
            .editor_panes
            .iter()
            .map(|pane| EditorPane {
                files: pane
                    .files
                    .iter()
                    .map(|file| {
                        if file.id == file_id {
                            without_preview(file.clone())
                        } else {
                            file.clone()
                        }
                    })
                    .collect(),
                ..pane.clone()
            })
            .collect(),
        ..tab.clone()
    })
}

pub fn close_editor_panes(tab: &WorkspaceTab) -> Option<&WorkspaceTab> {
    (!tab
        .editor_panes
        .iter()
        .any(|pane| pane.id == tab.content_id))
    .then_some(tab)
}

pub fn insert_tab_beside_active(
    mut tabs: Vec<WorkspaceTab>,
    tab: WorkspaceTab,
    active_id: Option<&str>,
) -> Vec<WorkspaceTab> {
    match tabs
        .iter()
        .position(|entry| Some(entry.id.as_str()) == active_id)
    {
        Some(index) => tabs.insert(index + 1, tab),
        None => tabs.push(tab),
    }
    tabs
}

fn usable_cwd(cwd: &str) -> Option<&str> {
    (!cwd.is_empty() && cwd != "~").then_some(cwd)
}

pub fn workspace_tab_cwd<'a>(tab: &'a WorkspaceTab, sessions: &'a [TabSession]) -> Option<&'a str> {
    if let Some(cwd) = sessions
        .iter()
        .find(|session| session.id == tab.content_id)
        .and_then(|session| usable_cwd(&session.cwd))
    {
        return Some(cwd);
    }
    let file = focused_file_tab(tab)?;
    usable_cwd(file.project_cwd.as_deref().unwrap_or(&file.cwd))
}

pub fn workspace_tab_worktree<'a>(
    tab: &'a WorkspaceTab,
    sessions: &'a [TabSession],
) -> Option<&'a str> {
    if let Some(session) = sessions
        .iter()
        .find(|session| session.id == tab.content_id && usable_cwd(&session.cwd).is_some())
    {
        return Some(session_work_cwd(session));
    }
    usable_cwd(&focused_file_tab(tab)?.cwd)
}

pub fn focused_workspace_tab_cwd<'a>(
    tab: &'a WorkspaceTab,
    sessions: &'a [TabSession],
) -> Option<&'a str> {
    if let Some(session) = sessions.iter().find(|session| session.id == tab.focused_id) {
        return Some(&session.cwd);
    }
    if let Some(file) = focused_file_tab(tab) {
        return Some(file.project_cwd.as_deref().unwrap_or(&file.cwd));
    }
    workspace_tab_cwd(tab, sessions)
}

pub fn find_open_session_tab<'a>(
    tabs: &'a [WorkspaceTab],
    sessions: &[TabSession],
    session_id: &str,
) -> Option<&'a WorkspaceTab> {
    if !sessions.iter().any(|session| session.id == session_id) {
        return None;
    }
    tabs.iter().find(|tab| tab.content_id == session_id)
}

pub fn switch_session_in_tab(
    tabs: &[WorkspaceTab],
    active_tab_id: &str,
    current_session_id: &str,
    target_session_id: &str,
) -> Option<Vec<WorkspaceTab>> {
    let active = tabs.iter().find(|tab| tab.id == active_tab_id)?;
    if active.content_id != current_session_id || !active.editor_panes.is_empty() {
        return None;
    }
    Some(
        tabs.iter()
            .map(|tab| {
                if tab.id == active_tab_id {
                    reset_tab_to_session(tab, target_session_id)
                } else {
                    tab.clone()
                }
            })
            .collect(),
    )
}

pub struct OpenedSession {
    pub tabs: Vec<WorkspaceTab>,
    pub tab_id: String,
}

pub fn open_workspace_session(
    tabs: &[WorkspaceTab],
    sessions: &[TabSession],
    session: &TabSession,
    new_tab_id: String,
) -> OpenedSession {
    if let Some(agent) = tabs
        .iter()
        .find(|tab| tab.agent && tab.content_id == session.id)
    {
        return OpenedSession {
            tabs: tabs.to_vec(),
            tab_id: agent.id.clone(),
        };
    }
    let in_deck = |tab: &WorkspaceTab| {
        tab.editor_panes.is_empty()
            && !tab.agent
            && same_project_path(
                workspace_tab_cwd(tab, sessions).unwrap_or("~"),
                &session.cwd,
            )
            && same_project_path(
                workspace_tab_worktree(tab, sessions).unwrap_or("~"),
                session_work_cwd(session),
            )
    };
    let current = tabs
        .iter()
        .find(|tab| in_deck(tab))
        .or_else(|| tabs.iter().find(|tab| tab.content_id == session.id));
    let Some(current) = current else {
        let created = new_tab(new_tab_id, &session.id);
        let tab_id = created.id.clone();
        let mut next = tabs.to_vec();
        next.push(created);
        return OpenedSession { tabs: next, tab_id };
    };
    let replaced = switch_session_in_tab(tabs, &current.id, &current.content_id, &session.id)
        .unwrap_or_else(|| {
            tabs.iter()
                .map(|tab| {
                    if tab.id == current.id {
                        reset_tab_to_session(tab, &session.id)
                    } else {
                        tab.clone()
                    }
                })
                .collect()
        });
    OpenedSession {
        tabs: replaced
            .into_iter()
            .filter(|tab| tab.id == current.id || (!in_deck(tab) && tab.content_id != session.id))
            .collect(),
        tab_id: current.id.clone(),
    }
}

pub fn filter_tabs_for_project<'a>(
    tabs: &'a [WorkspaceTab],
    sessions: &[TabSession],
    path: &str,
) -> Vec<&'a WorkspaceTab> {
    tabs.iter()
        .filter(|tab| {
            workspace_tab_cwd(tab, sessions).is_some_and(|cwd| same_project_path(cwd, path))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum WorkspaceTabClosePlan {
    Keep,
    Close {
        #[serde(rename = "nextActiveTabId", skip_serializing_if = "Option::is_none")]
        next_active_tab_id: Option<String>,
    },
}

pub fn plan_workspace_tab_close(
    tabs: &[WorkspaceTab],
    closing_tab_id: &str,
) -> WorkspaceTabClosePlan {
    let Some(closing_index) = tabs.iter().position(|tab| tab.id == closing_tab_id) else {
        return WorkspaceTabClosePlan::Keep;
    };
    let remaining: Vec<&WorkspaceTab> =
        tabs.iter().filter(|tab| tab.id != closing_tab_id).collect();
    let Some(next) = remaining
        .get(closing_index.saturating_sub(1))
        .or(remaining.first())
    else {
        return WorkspaceTabClosePlan::Keep;
    };
    WorkspaceTabClosePlan::Close {
        next_active_tab_id: Some(next.id.clone()),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedSession {
    pub id: String,
    #[serde(default)]
    pub inbox_ask: bool,
    #[serde(default)]
    pub busy: bool,
    #[serde(default)]
    pub preparing: bool,
    #[serde(default)]
    pub pending_approval: bool,
    #[serde(default)]
    pub pending_question: bool,
    #[serde(default)]
    pub queued_messages: bool,
}

pub fn releasable_session_ids(
    tabs: &[WorkspaceTab],
    sessions: &[LoadedSession],
    held: impl Fn(&str) -> bool,
) -> Vec<String> {
    let shown: HashSet<&str> = tabs
        .iter()
        .flat_map(|tab| [tab.content_id.as_str(), tab.focused_id.as_str()])
        .collect();
    let mut seen = HashSet::new();
    sessions
        .iter()
        .filter(|session| {
            !shown.contains(session.id.as_str())
                && !session.inbox_ask
                && !session.busy
                && !session.preparing
                && !session.pending_approval
                && !session.pending_question
                && !session.queued_messages
                && !held(&session.id)
        })
        .filter(|session| seen.insert(session.id.as_str()))
        .map(|session| session.id.clone())
        .collect()
}
