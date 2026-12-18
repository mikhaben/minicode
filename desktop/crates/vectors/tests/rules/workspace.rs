use std::collections::HashSet;

use minicode_app_client::rules::editor_preflight::collect_editor_blockers;
use minicode_app_client::rules::terminal_tabs::{
    TerminalCwdSession, TerminalMetaPatch, apply_terminal_meta, default_terminal_title,
    is_osc_color_query, list_running_terminals, new_terminal_cwd, osc_color_reply,
    running_terminal_chip_label, scan_osc_cwd, terminal_tab_label,
};
use minicode_app_client::rules::workspace_tabs::{
    FilePaneTab, LoadedSession, SnapshotDefaults, TabSession, TabVisitHistory, WorkspaceTab,
    adjacent_item_id, editor_tab_key, insert_tab_beside_active, next_terminal_title_from_files,
    normalize_workspace_tabs, open_workspace_file, open_workspace_session,
    parse_workspace_snapshot, pin_editor_file, plan_workspace_tab_close, releasable_session_ids,
    should_handle_list_navigation,
};
use minicode_protocol::HarnessId;
use serde_json::{Value, json};

use super::super::{pure_cases, text_field, typed};

fn to_json<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

fn tab_sessions(input: &Value) -> Result<Vec<TabSession>, String> {
    typed(&input["sessions"], "list of tab sessions")
}

fn tabs(input: &Value) -> Result<Vec<WorkspaceTab>, String> {
    typed(&input["tabs"], "list of workspace tabs")
}

pub fn project_return(cases: &Value) -> Result<(), String> {
    use minicode_app_client::rules::workspace_tabs::{
        ProjectReturnDecision, ProjectReturnMemory, plan_project_return,
    };
    pure_cases(cases, |input| {
        let memory: ProjectReturnMemory = typed(&input["memory"], "return memory")?;
        let sessions = tab_sessions(input)?;
        let blank = |id: &str| {
            input["sessions"].as_array().is_some_and(|sessions| {
                sessions.iter().any(|session| {
                    session["id"] == id
                        && session["blank"] == true
                        && !session["cwd"]
                            .as_str()
                            .unwrap_or_default()
                            .starts_with("remote://")
                })
            })
        };
        Ok(
            match plan_project_return(
                &memory,
                &tabs(input)?,
                &sessions,
                text_field(input, "activeTabId")?,
                text_field(input, "projectPath")?,
                blank,
            ) {
                ProjectReturnDecision::Keep => json!({ "action": "keep" }),
                ProjectReturnDecision::Create => json!({ "action": "create" }),
                ProjectReturnDecision::ReuseBlank { session_id } => {
                    json!({ "action": "reuse-blank", "sessionId": session_id })
                }
                ProjectReturnDecision::Activate { tab_id, pane_id } => {
                    json!({ "action": "activate", "tabId": tab_id, "paneId": pane_id })
                }
            },
        )
    })
}

pub fn open(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let file: FilePaneTab = typed(&input["file"], "file tab")?;
        let created: WorkspaceTab = typed(&input["created"], "workspace tab")?;
        let active = input["activeId"].as_str();
        let pin = input["pin"].as_bool().unwrap_or(false);
        let opened = open_workspace_file(
            &tabs(input)?,
            &file,
            created,
            |tabs, tab| insert_tab_beside_active(tabs, tab, active),
            pin,
        );
        let mut out = json!({ "tabs": to_json(&opened.tabs)?, "tabId": opened.tab_id });
        if let Some(pane) = opened.pane_id {
            out["paneId"] = Value::from(pane);
        }
        Ok(out)
    })
}

pub fn pin(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let tab: WorkspaceTab = typed(&input["tab"], "workspace tab")?;
        pin_editor_file(&tab, text_field(input, "fileId")?)
            .map_or(Ok(Value::Null), |tab| to_json(&tab))
    })
}

pub fn close_plan(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        to_json(&plan_workspace_tab_close(
            &tabs(input)?,
            text_field(input, "closingTabId")?,
        ))
    })
}

pub fn open_session(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let session: TabSession = typed(&input["session"], "tab session")?;
        let opened = open_workspace_session(
            &tabs(input)?,
            &tab_sessions(input)?,
            &session,
            text_field(input, "newTabId")?.to_owned(),
        );
        Ok(json!({ "tabs": to_json(&opened.tabs)?, "tabId": opened.tab_id }))
    })
}

pub fn releasable(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let sessions: Vec<LoadedSession> = typed(&input["sessions"], "list of loaded sessions")?;
        let held: Vec<String> = typed(&input["held"], "list of held ids")?;
        Ok(json!(releasable_session_ids(
            &tabs(input)?,
            &sessions,
            |id| held.iter().any(|held| held == id)
        )))
    })
}

pub fn visits(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let mut history = TabVisitHistory::new(text_field(input, "start")?);
        let mut out = Vec::new();
        for step in input["steps"]
            .as_array()
            .ok_or("input.steps is not a list")?
        {
            let next = if let Some(id) = step["record"].as_str() {
                Some(history.record(id))
            } else if step.get("back").is_some() {
                history.back()
            } else if step.get("forward").is_some() {
                history.forward()
            } else {
                let open: Vec<String> = typed(&step["prune"]["open"], "list of open ids")?;
                let open: HashSet<&str> = open.iter().map(String::as_str).collect();
                Some(history.prune(
                    &open,
                    step["prune"]["active"].as_str().ok_or("prune.active")?,
                ))
            };
            match next {
                Some(next) => {
                    out.push(to_json(&next)?);
                    history = next;
                }
                None => out.push(Value::Null),
            }
        }
        Ok(Value::Array(out))
    })
}

pub fn normalize(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let memory: Vec<(String, String)> = typed(&input["memory"], "memory pairs")?;
        let tabs = normalize_workspace_tabs(
            tabs(input)?,
            &tab_sessions(input)?,
            text_field(input, "activeTabId")?,
            text_field(input, "projectCwd")?,
            &memory,
        );
        Ok(json!(
            tabs.iter().map(|tab| tab.id.as_str()).collect::<Vec<_>>()
        ))
    })
}

pub fn snapshot(cases: &Value) -> Result<(), String> {
    let harness = || HarnessId::new("claude");
    let model = |_: &HarnessId, _: Option<&str>| String::new();
    let defaults = SnapshotDefaults {
        harness: &harness,
        model: &model,
    };
    pure_cases(cases, |input| {
        parse_workspace_snapshot(&input["raw"], &defaults)
            .map_or(Ok(Value::Null), |snapshot| to_json(&snapshot))
    })
}

pub fn editor_blockers(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let paths: Vec<String> = typed(&input["paths"], "list of paths")?;
        let files: Vec<FilePaneTab> = typed(&input["files"], "list of file tabs")?;
        to_json(&collect_editor_blockers(&paths, &files))
    })
}

pub fn tab_keys(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if !input["file"].is_null() {
            let file: FilePaneTab = typed(&input["file"], "file tab")?;
            return Ok(json!(editor_tab_key(&file)));
        }
        if let Some(adjacent) = input.get("adjacent") {
            let ids: Vec<String> = typed(&adjacent["ids"], "list of ids")?;
            let delta = adjacent["delta"].as_i64().ok_or("adjacent.delta")?;
            let delta = i32::try_from(delta).map_err(|error| error.to_string())?;
            return Ok(json!(adjacent_item_id(
                &ids,
                adjacent["current"].as_str(),
                delta
            )));
        }
        let navigation = &input["navigation"];
        let flag = |name: &str| navigation[name].as_bool().unwrap_or(false);
        Ok(json!(should_handle_list_navigation(
            flag("blockedTarget"),
            flag("emptyComposerTarget"),
            flag("surfaceOpen")
        )))
    })
}

pub fn chip_label(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let files: Vec<FilePaneTab> = typed(&input["files"], "list of file tabs")?;
        let running = list_running_terminals(&files);
        Ok(json!({ "running": to_json(&running)?, "label": running_terminal_chip_label(&running) }))
    })
}

fn meta_patch(patch: &Value) -> Result<TerminalMetaPatch, String> {
    Ok(TerminalMetaPatch {
        backend_terminal: patch
            .get("backendTerminal")
            .map(|backend| typed(backend, "backend terminal"))
            .transpose()?,
        title: patch["title"].as_str().map(str::to_owned),
        cwd: patch["cwd"].as_str().map(str::to_owned),
        foreground: patch
            .get("foreground")
            .map(|foreground| foreground.as_str().map(str::to_owned)),
    })
}

pub fn title(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(cwd) = input["cwd"].as_str() {
            return Ok(json!(default_terminal_title(cwd)));
        }
        if let Some(label) = input.get("label") {
            let file: FilePaneTab = typed(label, "file tab")?;
            return Ok(json!(terminal_tab_label(&file)));
        }
        if let Some(next) = input.get("next") {
            let files: Vec<FilePaneTab> = typed(&next["files"], "list of file tabs")?;
            return Ok(json!(next_terminal_title_from_files(
                &files,
                text_field(next, "cwd")?
            )));
        }
        if let Some(case) = input.get("newCwd") {
            let session = case.get("session").map(|session| TerminalCwdSession {
                cwd: session["cwd"].as_str().unwrap_or(""),
                worktree_cwd: session["worktreeCwd"].as_str(),
                worktree_removed: session["worktreeRemoved"].as_bool().unwrap_or(false),
            });
            return Ok(json!(new_terminal_cwd(
                case["activeFile"]["cwd"].as_str(),
                session.as_ref(),
                text_field(case, "fallback")?
            )));
        }
        let meta = &input["meta"];
        let file: FilePaneTab = typed(&meta["file"], "file tab")?;
        apply_terminal_meta(&file, &meta_patch(&meta["patch"])?)
            .map_or(Ok(Value::Null), |file| to_json(&file))
    })
}

pub fn chrome(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(osc) = input.get("osc") {
            let scan = scan_osc_cwd(text_field(osc, "chunk")?, text_field(osc, "buffer")?);
            let mut out = json!({ "rest": scan.rest });
            if let Some(cwd) = scan.cwd {
                out["cwd"] = Value::from(cwd);
            }
            return Ok(out);
        }
        if let Some(reply) = input.get("reply") {
            let code = reply["code"]
                .as_u64()
                .and_then(|code| u8::try_from(code).ok())
                .ok_or("reply.code")?;
            return Ok(json!(osc_color_reply(code, text_field(reply, "hex")?)));
        }
        Ok(json!(is_osc_color_query(text_field(input, "query")?)))
    })
}
