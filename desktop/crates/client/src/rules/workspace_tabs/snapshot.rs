use std::collections::{BTreeMap, HashSet};

use minicode_protocol::HarnessId;
use minicode_protocol::artifacts::ArtifactKind;
use minicode_protocol::sessions::RuntimeMode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::super::appearance_prefs::js_value_number;
use super::super::paths::{path_key, trim_slash};
use super::project_return::memory_set;
use super::{
    ArtifactTabSource, BackendTerminal, ChangeKind, CommitTabSource, DOCK_VIEWPORT, DockSide,
    EditorPane, FilePaneTab, ProjectReturnMemory, ProjectTerminalDock, SessionChangesSource,
    SubagentTabSource, TabSession, WorkspaceTab, clamp_dock_size, is_false, is_terminal_tab,
    new_tab, normalize_workspace_tabs, reconcile_project_return,
};
use minicode_kernel::js_trim;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StubBackend {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSessionStub {
    pub id: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pending_model_choice: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<StubBackend>,
    pub cwd: String,
    pub harness: HarnessId,
    pub model: String,
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_ask: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_cwd: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub worktree_removed: bool,
}

impl WorkspaceSessionStub {
    pub fn tab_session(&self) -> TabSession {
        TabSession {
            id: self.id.clone(),
            cwd: self.cwd.clone(),
            worktree_cwd: self.worktree_cwd.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectReturnTarget {
    pub project_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSnapshot {
    pub tabs: Vec<WorkspaceTab>,
    pub sessions: Vec<WorkspaceSessionStub>,
    pub active_tab_id: String,
    pub project_cwd: String,
    pub project_terminals: Vec<ProjectTerminalDock>,
    #[serde(default)]
    pub project_return_targets: Vec<ProjectReturnTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_dock_side: Option<DockSide>,
}

pub struct SnapshotDefaults<'a> {
    pub harness: &'a dyn Fn() -> HarnessId,
    pub model: &'a dyn Fn(&HarnessId, Option<&str>) -> String,
}

pub const HOST_HARNESSES: [&str; 5] = ["claude", "codex", "opencode", "pi", "antigravity"];
pub const RUNTIME_MODES: [(&str, RuntimeMode); 4] = [
    ("supervised", RuntimeMode::Supervised),
    ("auto-accept-edits", RuntimeMode::AutoAcceptEdits),
    ("auto", RuntimeMode::Auto),
    ("full-access", RuntimeMode::FullAccess),
];

fn snapshot_sessions(snapshot: &WorkspaceSnapshot) -> Vec<TabSession> {
    snapshot
        .sessions
        .iter()
        .map(WorkspaceSessionStub::tab_session)
        .collect()
}

fn with_project_return_targets(
    mut snapshot: WorkspaceSnapshot,
    memory: &ProjectReturnMemory,
) -> WorkspaceSnapshot {
    let valid = reconcile_project_return(memory, &snapshot.tabs, &snapshot_sessions(&snapshot), "");
    snapshot.project_return_targets = valid
        .into_iter()
        .map(|(project_path, tab_id)| ProjectReturnTarget {
            project_path,
            tab_id: Some(tab_id),
        })
        .collect();
    snapshot
}

fn one_session_per_deck(
    mut snapshot: WorkspaceSnapshot,
    memory: &ProjectReturnMemory,
) -> WorkspaceSnapshot {
    let sessions = snapshot_sessions(&snapshot);
    let tabs = std::mem::take(&mut snapshot.tabs);
    snapshot.tabs = normalize_workspace_tabs(
        tabs,
        &sessions,
        &snapshot.active_tab_id,
        &snapshot.project_cwd,
        memory,
    );
    if !snapshot
        .tabs
        .iter()
        .any(|tab| tab.id == snapshot.active_tab_id)
    {
        snapshot.active_tab_id = snapshot
            .tabs
            .first()
            .map_or_else(String::new, |tab| tab.id.clone());
    }
    snapshot
}

fn parse_project_return_targets(raw: &Value) -> ProjectReturnMemory {
    let mut memory = ProjectReturnMemory::new();
    for entry in raw.as_array().into_iter().flatten() {
        let Some(project) = entry["projectPath"]
            .as_str()
            .filter(|path| !js_trim(path).is_empty())
        else {
            continue;
        };
        let Some(tab) = entry["tabId"]
            .as_str()
            .map(js_trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        memory_set(&mut memory, path_key(project), tab);
    }
    memory
}

fn non_empty_str(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn trimmed_str(value: &Value) -> Option<&str> {
    value.as_str().map(js_trim).filter(|text| !text.is_empty())
}

pub fn parse_workspace_snapshot(
    raw: &Value,
    defaults: &SnapshotDefaults<'_>,
) -> Option<WorkspaceSnapshot> {
    let value = raw.as_object()?;
    let raw_tabs = value.get("tabs")?.as_array()?;
    let active = value.get("activeTabId")?.as_str()?;
    let tabs: Vec<WorkspaceTab> = raw_tabs.iter().filter_map(sanitize_tab).collect();
    let first = tabs.first()?.id.clone();
    let sessions = value
        .get("sessions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|stub| sanitize_stub(stub, defaults))
        .collect();
    let active_tab_id = if tabs.iter().any(|tab| tab.id == active) {
        active.to_owned()
    } else {
        first
    };
    let project_cwd = value
        .get("projectCwd")
        .and_then(trimmed_str)
        .unwrap_or("~")
        .to_owned();
    let project_terminals = value
        .get("projectTerminals")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(sanitize_project_terminal)
        .collect();
    let memory =
        parse_project_return_targets(value.get("projectReturnTargets").unwrap_or(&Value::Null));
    let snapshot = WorkspaceSnapshot {
        tabs,
        sessions,
        active_tab_id,
        project_cwd,
        project_terminals,
        project_return_targets: Vec::new(),
        last_dock_side: value.get("lastDockSide").and_then(DockSide::parse),
    };
    Some(with_project_return_targets(
        one_session_per_deck(snapshot, &memory),
        &memory,
    ))
}

pub fn collect_workspace_snapshot(
    live: WorkspaceSnapshot,
    memory: &ProjectReturnMemory,
    keep_tab: impl Fn(&WorkspaceTab) -> bool,
) -> Value {
    let WorkspaceSnapshot {
        tabs,
        sessions,
        active_tab_id,
        project_cwd,
        project_terminals,
        last_dock_side,
        ..
    } = live;
    let kept: Vec<&WorkspaceTab> = tabs.iter().filter(|tab| keep_tab(tab)).collect();
    let kept_ids: HashSet<&str> = kept.iter().map(|tab| tab.content_id.as_str()).collect();
    let dropped: HashSet<&str> = tabs
        .iter()
        .filter(|tab| !kept.iter().any(|kept| kept.id == tab.id))
        .map(|tab| tab.content_id.as_str())
        .filter(|id| !kept_ids.contains(id))
        .collect();
    let snapshot = without_inbox_sessions(WorkspaceSnapshot {
        tabs: kept
            .iter()
            .filter_map(|tab| serde_json::to_value(tab).ok())
            .filter_map(|value| sanitize_tab(&value))
            .collect(),
        sessions: sessions
            .into_iter()
            .filter(|session| !session.id.is_empty() && !dropped.contains(session.id.as_str()))
            .map(|session| WorkspaceSessionStub {
                cwd: if session.cwd.is_empty() {
                    "~".to_owned()
                } else {
                    session.cwd.clone()
                },
                ..session
            })
            .collect(),
        active_tab_id,
        project_cwd: Some(js_trim(&project_cwd))
            .filter(|cwd| !cwd.is_empty())
            .unwrap_or("~")
            .to_owned(),
        project_terminals: project_terminals
            .iter()
            .filter_map(|dock| serde_json::to_value(dock).ok())
            .filter_map(|value| sanitize_project_terminal(&value))
            .collect(),
        project_return_targets: Vec::new(),
        last_dock_side,
    });
    let normalized = with_project_return_targets(one_session_per_deck(snapshot, memory), memory);
    let mut value = serde_json::to_value(&normalized).unwrap_or(Value::Null);
    if let Some(stored_tabs) = value.get_mut("tabs").and_then(Value::as_array_mut) {
        for tab in stored_tabs {
            if let Some(tab) = tab.as_object_mut() {
                let content = tab.remove("contentId").unwrap_or(Value::Null);
                let mut layout = Map::new();
                layout.insert("type".into(), Value::from("leaf"));
                layout.insert("id".into(), content);
                tab.insert("layout".into(), Value::Object(layout));
            }
        }
    }
    value
}

fn without_inbox_sessions(mut snapshot: WorkspaceSnapshot) -> WorkspaceSnapshot {
    let inbox: HashSet<String> = snapshot
        .sessions
        .iter()
        .filter(|session| session.inbox_ask.is_some())
        .map(|session| session.id.clone())
        .collect();
    if inbox.is_empty() {
        return snapshot;
    }
    snapshot.tabs.retain(|tab| !inbox.contains(&tab.content_id));
    snapshot
        .sessions
        .retain(|session| session.inbox_ask.is_none());
    if !snapshot
        .tabs
        .iter()
        .any(|tab| tab.id == snapshot.active_tab_id)
    {
        snapshot.active_tab_id = snapshot
            .tabs
            .first()
            .map_or_else(String::new, |tab| tab.id.clone());
    }
    snapshot
}

fn sanitize_stub(raw: &Value, defaults: &SnapshotDefaults<'_>) -> Option<WorkspaceSessionStub> {
    let value = raw.as_object()?;
    let id = non_empty_str(value.get("id")?)?;
    let raw_harness = value.get("harness").and_then(Value::as_str)?;
    let harness = if HOST_HARNESSES.contains(&raw_harness) {
        HarnessId::new(raw_harness)
    } else {
        (defaults.harness)()
    };
    let runtime_mode = value
        .get("runtimeMode")
        .and_then(Value::as_str)
        .and_then(|mode| RUNTIME_MODES.iter().find(|(name, _)| *name == mode))
        .map(|(_, mode)| *mode)?;
    let model_settings: BTreeMap<String, String> = value
        .get("modelSettings")
        .and_then(Value::as_object)
        .map(|settings| {
            settings
                .iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|text| (key.clone(), text.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    let raw_cwd = value.get("cwd").and_then(Value::as_str).map(js_trim);
    let harness_kept = harness.as_str() == raw_harness;
    let backend = value.get("backend").and_then(|backend| {
        let session_id = non_empty_str(backend.get("sessionId")?)?;
        Some(StubBackend {
            session_id: session_id.to_owned(),
            project_id: backend
                .get("projectId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            run_id: backend
                .get("runId")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    });
    Some(WorkspaceSessionStub {
        id: id.to_owned(),
        pending_model_choice: value.get("pendingModelChoice") == Some(&Value::Bool(true)),
        backend,
        cwd: raw_cwd
            .filter(|cwd| !cwd.is_empty())
            .unwrap_or("~")
            .to_owned(),
        model: if harness_kept {
            value
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        } else {
            (defaults.model)(&harness, raw_cwd)
        },
        harness,
        model_settings: if harness_kept {
            model_settings
        } else {
            BTreeMap::new()
        },
        runtime_mode,
        title: value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        inbox_ask: value.get("inboxAsk").filter(|ask| ask.is_object()).cloned(),
        provider_session_id: value
            .get("providerSessionId")
            .and_then(non_empty_str)
            .map(str::to_owned),
        branch: value.get("branch").and_then(trimmed_str).map(str::to_owned),
        worktree_cwd: value
            .get("worktreeCwd")
            .and_then(trimmed_str)
            .map(str::to_owned),
        worktree_removed: value.get("worktreeRemoved") == Some(&Value::Bool(true)),
    })
}

fn sanitize_tab(raw: &Value) -> Option<WorkspaceTab> {
    let value = raw.as_object()?;
    let id = non_empty_str(value.get("id")?)?;
    let content_id = match value.get("contentId").and_then(Value::as_str) {
        Some(content) => content,
        None => value
            .get("layout")
            .filter(|layout| layout["type"] == "leaf")
            .and_then(|layout| layout["id"].as_str())
            .unwrap_or(""),
    };
    if content_id.is_empty() {
        return None;
    }
    let (panes, invalid) = sanitize_panes(value.get("editorPanes").unwrap_or(&Value::Null));
    if invalid.iter().any(|invalid| invalid == content_id) {
        return None;
    }
    Some(WorkspaceTab {
        id: id.to_owned(),
        editor_panes: panes
            .into_iter()
            .filter(|pane| pane.id == content_id)
            .collect(),
        agent: value.get("agent") == Some(&Value::Bool(true)),
        overview_open: value.get("overviewOpen") == Some(&Value::Bool(true)),
        ..new_tab(String::new(), content_id)
    })
}

fn sanitize_panes(raw: &Value) -> (Vec<EditorPane>, Vec<String>) {
    let mut panes = Vec::new();
    let mut invalid = Vec::new();
    for entry in raw.as_array().into_iter().flatten() {
        if let Some(pane) = sanitize_pane(entry) {
            panes.push(pane);
        } else if let Some(id) = entry.get("id").and_then(non_empty_str) {
            invalid.push(id.to_owned());
        }
    }
    (panes, invalid)
}

fn sanitize_pane(raw: &Value) -> Option<EditorPane> {
    let value = raw.as_object()?;
    let id = non_empty_str(value.get("id")?)?;
    let files: Vec<FilePaneTab> = value
        .get("files")?
        .as_array()?
        .iter()
        .filter_map(sanitize_file)
        .collect();
    let first = files.first()?.id.clone();
    let active_file_id = value
        .get("activeFileId")
        .and_then(Value::as_str)
        .filter(|active| files.iter().any(|file| file.id == *active))
        .map_or(first, str::to_owned);
    Some(EditorPane {
        id: id.to_owned(),
        files,
        active_file_id,
    })
}

fn sanitize_file(raw: &Value) -> Option<FilePaneTab> {
    let value = raw.as_object()?;
    let id = non_empty_str(value.get("id")?)?;
    let path = non_empty_str(value.get("path")?)?;
    let cwd = non_empty_str(value.get("cwd")?)?;
    let flag = |name: &str| value.get(name) == Some(&Value::Bool(true));
    let artifact = value.get("artifact").map(sanitize_artifact);
    if artifact.as_ref().is_some_and(Option::is_none) {
        return None;
    }
    let subagent = value.get("subagent").map(sanitize_subagent);
    if subagent.as_ref().is_some_and(Option::is_none) {
        return None;
    }
    let commit = value.get("commit").map(sanitize_commit);
    if commit.as_ref().is_some_and(Option::is_none) {
        return None;
    }
    let session_changes = value.get("sessionChanges").map(sanitize_session_changes);
    if session_changes.as_ref().is_some_and(Option::is_none) {
        return None;
    }
    let (artifact, subagent, commit, session_changes) = (
        artifact.flatten(),
        subagent.flatten(),
        commit.flatten(),
        session_changes.flatten(),
    );
    if session_changes.is_some() && (commit.is_some() || flag("changes") || flag("terminal")) {
        return None;
    }
    if commit.is_some()
        && (flag("review") || flag("changes") || session_changes.is_some() || flag("terminal"))
    {
        return None;
    }
    let terminal = flag("terminal");
    let backend_terminal = value
        .get("backendTerminal")
        .filter(|_| terminal)
        .and_then(|backend| {
            let terminal_id = non_empty_str(backend.get("terminalId")?)?;
            Some(BackendTerminal {
                terminal_id: terminal_id.to_owned(),
                env: backend
                    .get("env")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        });
    let change_kind = match value.get("changeKind").and_then(Value::as_str) {
        Some("staged") => Some(ChangeKind::Staged),
        Some("unstaged") => Some(ChangeKind::Unstaged),
        _ => None,
    };
    Some(FilePaneTab {
        id: id.to_owned(),
        path: path.to_owned(),
        cwd: cwd.to_owned(),
        project_cwd: value
            .get("projectCwd")
            .and_then(non_empty_str)
            .map(str::to_owned),
        review: flag("review") || flag("changes") || session_changes.is_some(),
        changes: flag("changes"),
        change_kind,
        session_changes,
        commit,
        artifact,
        subagent,
        terminal_detached: terminal && backend_terminal.is_none(),
        backend_terminal,
        terminal,
        foreground: None,
        preview: flag("preview"),
    })
}

fn sanitize_session_changes(raw: &Value) -> Option<SessionChangesSource> {
    let session_id = trimmed_str(raw.get("sessionId")?)?;
    Some(SessionChangesSource {
        session_id: session_id.to_owned(),
    })
}

fn sanitize_commit(raw: &Value) -> Option<CommitTabSource> {
    let value = raw.as_object()?;
    Some(CommitTabSource {
        sha: trimmed_str(value.get("sha")?)?.to_owned(),
        short_sha: trimmed_str(value.get("shortSha")?)?.to_owned(),
        subject: value.get("subject")?.as_str()?.to_owned(),
    })
}

fn optional_name(value: Option<&Value>) -> Result<Option<String>, ()> {
    match value {
        None => Ok(None),
        Some(value) => non_empty_str(value)
            .map(|text| Some(text.to_owned()))
            .ok_or(()),
    }
}

fn sanitize_artifact(raw: &Value) -> Option<ArtifactTabSource> {
    let value = raw.as_object()?;
    let kind = match value.get("kind")?.as_str()? {
        "document" => ArtifactKind::Document,
        "html" => ArtifactKind::Html,
        _ => return None,
    };
    Some(ArtifactTabSource {
        id: non_empty_str(value.get("id")?)?.to_owned(),
        title: value.get("title")?.as_str()?.to_owned(),
        kind,
        env: optional_name(value.get("env")).ok()?,
    })
}

fn sanitize_subagent(raw: &Value) -> Option<SubagentTabSource> {
    let value = raw.as_object()?;
    Some(SubagentTabSource {
        session_id: non_empty_str(value.get("sessionId")?)?.to_owned(),
        block_id: non_empty_str(value.get("blockId")?)?.to_owned(),
        title: value.get("title")?.as_str()?.to_owned(),
        env: optional_name(value.get("env")).ok()?,
        agent_id: optional_name(value.get("agentId")).ok()?,
    })
}

fn sanitize_project_terminal(raw: &Value) -> Option<ProjectTerminalDock> {
    let value = raw.as_object()?;
    let project_path = value
        .get("projectPath")?
        .as_str()
        .filter(|path| !js_trim(path).is_empty())?;
    let side = DockSide::parse(value.get("side")?)?;
    let pane = sanitize_pane(value.get("pane")?)?;
    let files: Vec<FilePaneTab> = pane.files.into_iter().filter(is_terminal_tab).collect();
    let first = files.first()?.id.clone();
    let active_file_id = if files.iter().any(|file| file.id == pane.active_file_id) {
        pane.active_file_id
    } else {
        first
    };
    Some(ProjectTerminalDock {
        project_path: trim_slash(project_path).to_owned(),
        pane: EditorPane {
            id: pane.id,
            files,
            active_file_id,
        },
        side,
        size: clamp_dock_size(side, js_value_number(value.get("size")), DOCK_VIEWPORT),
        open: value.get("open") != Some(&Value::Bool(false)),
    })
}
