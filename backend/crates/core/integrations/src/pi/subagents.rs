use serde_json::{Map, Value};

use super::protocol::content_text;
use super::tools;
use minicode_harness::api::HarnessEvent;
use minicode_protocol::sessions::AgentStepKind;

const BATCH_TITLE: &str = "Delegate subagents";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackgroundSubagent {
    pub(crate) run_id: String,
    pub(crate) call_id: String,
    pub(crate) title: String,
    pub(crate) model: Option<String>,
    pub(crate) batch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackgroundCompletion {
    pub(crate) run_id: String,
    pub(crate) status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackgroundStopResult {
    pub(crate) request_id: String,
    pub(crate) outcome: Option<Result<(), String>>,
}

pub(crate) fn background_launch(
    call: &str,
    input: &Map<String, Value>,
    result: Option<&Value>,
) -> Option<BackgroundSubagent> {
    let details = result?.get("details")?.as_object()?;
    if !records(details.get("results")).is_empty() || !records(details.get("progress")).is_empty() {
        return None;
    }
    let run_id = field(details, "runId").or_else(|| field(details, "asyncId"))?;
    Some(BackgroundSubagent {
        run_id: run_id.to_owned(),
        call_id: call.to_owned(),
        title: tools::title("subagent", input),
        model: field(input, "model").map(str::to_owned),
        batch: input.get("tasks").is_some_and(Value::is_array)
            || input.get("chain").is_some_and(Value::is_array),
    })
}

pub(crate) fn background_completions(
    message: &Value,
) -> Option<(Vec<BackgroundCompletion>, String)> {
    if field(message.as_object()?, "role") != Some("custom")
        || field(message.as_object()?, "customType") != Some("subagent-notify")
    {
        return None;
    }
    let runs = records(message.pointer("/details/runs"));
    let completions = runs
        .iter()
        .filter_map(|run| {
            let status = field(run, "status")?;
            matches!(status, "completed" | "failed" | "paused" | "stopped").then(|| {
                Some(BackgroundCompletion {
                    run_id: field(run, "runId")?.to_owned(),
                    status: status.to_owned(),
                })
            })?
        })
        .collect();
    Some((completions, content_text(message.get("content"))))
}

pub(crate) fn background_stop_result(message: &Value) -> Option<BackgroundStopResult> {
    let message = message.as_object()?;
    if field(message, "role") != Some("custom")
        || field(message, "customType") != Some("subagent-slash-result")
    {
        return None;
    }
    let details = message.get("details")?.as_object()?;
    let request_id = field(details, "requestId")?.to_owned();
    let result = details.get("result")?;
    let result_details = result.get("details")?.as_object()?;
    let results = records(result_details.get("results"));
    let failed = result.get("isError") == Some(&Value::Bool(true))
        || results.iter().any(|entry| {
            entry
                .get("exitCode")
                .and_then(Value::as_f64)
                .is_some_and(|code| code > 0.0)
                || matches!(field(entry, "status"), Some("failed" | "aborted"))
                || matches!(
                    entry
                        .get("progress")
                        .and_then(Value::as_object)
                        .and_then(|progress| field(progress, "status")),
                    Some("failed" | "aborted")
                )
        });
    let terminal = failed || field(result_details, "mode") == Some("management");
    let text = content_text(result.get("content"));
    Some(BackgroundStopResult {
        request_id,
        outcome: terminal.then(|| {
            if failed {
                Err(if text.trim().is_empty() {
                    "pi-subagents did not stop the background run".into()
                } else {
                    text
                })
            } else {
                Ok(())
            }
        }),
    })
}

pub(crate) fn subagent_events(
    call: &str,
    input: &Map<String, Value>,
    result: Option<&Value>,
    completed: bool,
    is_error: bool,
) -> Vec<HarnessEvent> {
    let Some(details) = result
        .and_then(|result| result.get("details"))
        .filter(|details| details.is_object())
    else {
        return Vec::new();
    };
    let results = records(details.get("results"));
    let progress = records(details.get("progress"));
    let entries = if progress.is_empty() {
        &results
    } else {
        &progress
    };
    if entries.is_empty() {
        return Vec::new();
    }
    let batch = entries.len() > 1
        || input.get("tasks").is_some_and(Value::is_array)
        || input.get("chain").is_some_and(Value::is_array);
    let mut events = Vec::new();
    if batch {
        events.push(HarnessEvent::ToolUpdated {
            call_id: call.to_owned(),
            title: Some(BATCH_TITLE.into()),
            kind: Some("other".into()),
            status: None,
            detail: None,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        });
    }
    let background = details
        .get("async")
        .and_then(|state| state.get("state"))
        .and_then(Value::as_str)
        == Some("running");
    let empty = Map::new();
    for (at, entry) in entries.iter().enumerate() {
        let key = entry
            .get("index")
            .filter(|key| key.is_number() || key.is_string())
            .map_or_else(|| at.to_string(), key_text);
        let row = if batch {
            format!("{call}:agent:{key}")
        } else {
            call.to_owned()
        };
        let last = if progress.is_empty() {
            *entry
        } else {
            results
                .iter()
                .find(|item| {
                    (item.get("id").is_some_and(|id| !id.is_null())
                        && item.get("id") == entry.get("id"))
                        || item.get("index").map(key_text).as_deref() == Some(key.as_str())
                })
                .copied()
                .unwrap_or(&empty)
        };
        let entry_status = field(entry, "status");
        let exit_code = last.get("exitCode").and_then(Value::as_f64);
        let failed = matches!(entry_status, Some("failed" | "aborted"))
            || last.get("aborted") == Some(&Value::Bool(true))
            || matches!(field(last, "stopReason"), Some("error" | "aborted"))
            || exit_code.is_some_and(|code| code > 0.0)
            || (completed
                && is_error
                && last.get("exitCode").is_none_or(Value::is_null)
                && entry.get("status").is_none_or(Value::is_null));
        let status = if failed {
            "failed"
        } else if entry_status == Some("completed") || (completed && !background) {
            "completed"
        } else {
            "in_progress"
        };
        let name = ["description", "task", "agent"]
            .iter()
            .find_map(|key| field(entry, key))
            .unwrap_or("Subagent")
            .to_owned();
        let agent_type = field(entry, "agent").map(str::to_owned);
        let model = field(entry, "model")
            .or_else(|| field(last, "model"))
            .map(str::to_owned)
            .or_else(|| last_model(last));
        let report = ["output", "errorMessage", "error"]
            .iter()
            .find_map(|key| field(last, key))
            .map(str::to_owned)
            .or_else(|| {
                failed.then(|| {
                    field(last, "stderr")
                        .unwrap_or("Subagent failed.")
                        .to_owned()
                })
            });
        events.push(HarnessEvent::ToolUpdated {
            call_id: row.clone(),
            title: Some(name.clone()),
            kind: Some("agent".into()),
            status: Some(status.into()),
            detail: report,
            preview: None,
            paths: Vec::new(),
            agent_model: model,
        });
        let step = |step_id: String, kind: AgentStepKind, text: String| HarnessEvent::AgentStep {
            call_id: row.clone(),
            step_id,
            kind,
            text,
            tool_kind: None,
            status: None,
            detail: None,
            preview: None,
            agent_name: Some(name.clone()),
            agent_type: agent_type.clone(),
        };
        message_steps(&row, last, status, &step, &mut events);
        let count = entry
            .get("toolCount")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as i64;
        let current = field(entry, "currentTool");
        let recent = records(entry.get("recentTools"));
        let recent_len = i64::try_from(recent.len()).unwrap_or(i64::MAX);
        for (index, tool) in recent.iter().rev().enumerate() {
            let Some(tool_name) = field(tool, "tool") else {
                continue;
            };
            let index = i64::try_from(index).unwrap_or(i64::MAX);
            let number = count - i64::from(current.is_some()) - recent_len + index + 1;
            let mut event = step(
                format!("{row}:tool:{number}"),
                AgentStepKind::Tool,
                joined(tool_name, field(tool, "args")),
            );
            set_tool(&mut event, tools::kind(tool_name), "completed");
            events.push(event);
        }
        if let Some(tool_name) = current {
            let mut event = step(
                format!("{row}:tool:{count}"),
                AgentStepKind::Tool,
                joined(tool_name, field(entry, "currentToolArgs")),
            );
            set_tool(&mut event, tools::kind(tool_name), status);
            events.push(event);
        }
        let output: Vec<&str> = entry
            .get("recentOutput")
            .and_then(Value::as_array)
            .map(|lines| lines.iter().rev().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if !output.is_empty() {
            let requests = entry
                .get("requests")
                .filter(|requests| !requests.is_null())
                .map_or_else(|| count.to_string(), key_text);
            events.push(step(
                format!("{row}:output:{requests}"),
                AgentStepKind::Message,
                output.join("\n"),
            ));
        }
    }
    events
}

fn message_steps(
    row: &str,
    last: &Map<String, Value>,
    status: &str,
    step: &dyn Fn(String, AgentStepKind, String) -> HarnessEvent,
    events: &mut Vec<HarnessEvent>,
) {
    let messages = records(last.get("messages"));
    let outcome = |id: Option<&str>| {
        messages.iter().rev().find(|message| {
            field(message, "role") == Some("toolResult")
                && message.get("toolCallId").and_then(Value::as_str) == id
        })
    };
    for (at, message) in messages.iter().enumerate() {
        if field(message, "role") != Some("assistant") {
            continue;
        }
        for (part_at, part) in records(message.get("content")).iter().enumerate() {
            let id = format!("{row}:message:{at}:{part_at}");
            match field(part, "type") {
                Some("text") => {
                    if let Some(text) = field(part, "text") {
                        events.push(step(id, AgentStepKind::Message, text.to_owned()));
                    }
                }
                Some("thinking") => {
                    if let Some(text) = field(part, "thinking") {
                        events.push(step(id, AgentStepKind::Reasoning, text.to_owned()));
                    }
                }
                Some("toolCall") => {
                    let call = field(part, "id");
                    let name = field(part, "name").unwrap_or("tool");
                    let args = part
                        .get("arguments")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    let result = outcome(call);
                    let output = content_text(result.and_then(|result| result.get("content")));
                    let failed = result
                        .is_some_and(|result| result.get("isError") == Some(&Value::Bool(true)));
                    let tool_status = match result {
                        Some(_) if failed => "failed",
                        Some(_) => "completed",
                        None => status,
                    };
                    let mut event = step(
                        format!(
                            "{row}:tool:{}",
                            call.map_or_else(|| format!("{at}:{part_at}"), str::to_owned)
                        ),
                        AgentStepKind::Tool,
                        tools::title(name, &args),
                    );
                    set_tool(&mut event, tools::kind(name), tool_status);
                    if let HarnessEvent::AgentStep {
                        detail, preview, ..
                    } = &mut event
                    {
                        *detail = (failed && !output.is_empty()).then(|| output.clone());
                        *preview = tools::preview(name, &args, Some(&output));
                    }
                    events.push(event);
                }
                _ => {}
            }
        }
    }
}

fn set_tool(event: &mut HarnessEvent, kind: String, state: &str) {
    if let HarnessEvent::AgentStep {
        tool_kind, status, ..
    } = event
    {
        *tool_kind = Some(kind);
        *status = Some(state.to_owned());
    }
}

fn last_model(last: &Map<String, Value>) -> Option<String> {
    records(last.get("messages"))
        .iter()
        .filter(|message| field(message, "role") == Some("assistant"))
        .filter_map(|message| field(message, "model"))
        .next_back()
        .map(str::to_owned)
}

fn joined(name: &str, args: Option<&str>) -> String {
    match args {
        Some(args) => format!("{name} {args}"),
        None => name.to_owned(),
    }
}

fn key_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn records(value: Option<&Value>) -> Vec<&Map<String, Value>> {
    value
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default()
}

fn field<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    minicode_harness::shared::json::nonblank(map.get(key))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use minicode_protocol::sessions::{AgentStep, Block, RuntimeMode, Session, ToolBlock};
    use minicode_transcript::apply::apply_harness_event;

    fn session() -> Session {
        Session {
            id: "session".into(),
            harness: crate::pi::ID,
            model: String::new(),
            model_settings: BTreeMap::new(),
            runtime_mode: RuntimeMode::Supervised,
            title: String::new(),
            cwd: "/repo".into(),
            busy: false,
            background_tasks: Vec::new(),
            background_agents: 0,
            native_agents: Vec::new(),
            provider_retry: None,
            pending_agent_messages: Vec::new(),
            queued_messages: Vec::new(),
            sending: Vec::new(),
            queue_status: None,
            queue_pause: None,
            uncertain_queue_ids: Vec::new(),
            editing_queued_message_id: None,
            usage_limit: None,
            provider_session_id: None,
            provider_transcript: None,
            handoff: None,
            context: None,
            linked_work_item: None,
            pending_question: None,
            branch: None,
            worktree_cwd: None,
            workspace_mode: None,
            worktree_base: None,
            worktree_removed: false,
            automation_id: None,
            inbox_ask: None,
            blocks: Vec::new(),
            parent_session_id: None,
            fallback_disabled: false,
            fallback_models: Vec::new(),
        }
    }

    fn apply(events: &[HarnessEvent]) -> Session {
        let mut session = session();
        for event in events {
            apply_harness_event(&mut session, event);
        }
        session
    }

    fn tools_of(session: &Session) -> Vec<&ToolBlock> {
        session
            .blocks
            .iter()
            .filter_map(|block| match &**block {
                Block::Tool(tool) => Some(tool),
                _ => None,
            })
            .collect()
    }

    fn steps(tool: &ToolBlock) -> &[AgentStep] {
        tool.agent_run
            .as_ref()
            .map_or(&[], |run| run.steps.as_slice())
    }

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn repeated_snapshots_merge_into_one_trail() {
        let result = json!({"details": {"results": [{"agent": "scout", "task": "Check auth",
            "model": "claude-haiku-4-5", "exitCode": 0, "messages": [
                {"role": "user", "content": [{"type": "text", "text": "Private task input"}]},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "Follow the imports"},
                    {"type": "text", "text": "Reading auth"},
                    {"type": "toolCall", "id": "read-1", "name": "read", "arguments": {"path": "auth.ts"}}]}]}]}});
        let input = Map::new();
        let started = subagent_events("spawn", &input, Some(&result), false, false);
        let mut completed = result.clone();
        if let Some(messages) = completed["details"]["results"][0]["messages"].as_array_mut() {
            messages.push(
                json!({"role": "toolResult", "toolCallId": "read-1", "isError": true,
                                 "content": [{"type": "text", "text": "Missing file"}]}),
            );
        }
        let mut events = started.clone();
        events.extend(started);
        events.extend(subagent_events(
            "spawn",
            &input,
            Some(&completed),
            true,
            false,
        ));
        let session = apply(&events);
        let rows = tools_of(&session);
        assert_eq!(rows.len(), 1);
        let run = rows[0].agent_run.as_ref().expect("an agent run");
        assert_eq!(run.model.as_deref(), Some("claude-haiku-4-5"));
        let seen: Vec<(AgentStepKind, &str, Option<&str>, Option<&str>)> = run
            .steps
            .iter()
            .map(|step| {
                (
                    step.kind,
                    step.text.as_str(),
                    step.status.as_deref(),
                    step.detail.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                (AgentStepKind::Reasoning, "Follow the imports", None, None),
                (AgentStepKind::Message, "Reading auth", None, None),
                (
                    AgentStepKind::Tool,
                    "Read auth.ts",
                    Some("failed"),
                    Some("Missing file")
                ),
            ]
        );
    }

    #[test]
    fn a_batch_gives_each_subagent_its_own_row() {
        let results: Vec<Value> = ["first", "second"]
            .iter()
            .enumerate()
            .map(|(index, task)| {
                json!({"agent": "scout", "task": task, "exitCode": index,
                       "stderr": if index == 1 { "Provider failed" } else { "" },
                       "messages": [{"role": "assistant", "content": [
                           {"type": "toolCall", "id": "same", "name": "read",
                            "arguments": {"path": format!("{task}.ts")}}]}]})
            })
            .collect();
        let result = json!({"details": {"results": results}});
        let input = object(json!({"tasks": [{}, {}]}));
        let session = apply(&subagent_events("batch", &input, Some(&result), true, true));
        let rows = tools_of(&session);
        assert_eq!(rows[0].kind.as_deref(), Some("other"));
        let agents: Vec<&&ToolBlock> = rows
            .iter()
            .filter(|tool| tool.kind.as_deref() == Some("agent"))
            .collect();
        let shown: Vec<(&str, Option<&str>, Option<&str>)> = agents
            .iter()
            .map(|tool| {
                (
                    tool.title.as_str(),
                    tool.status.as_deref(),
                    tool.detail.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("first", Some("completed"), None),
                ("second", Some("failed"), Some("Provider failed"))
            ]
        );
        assert_eq!(steps(agents[0])[0].text, "Read first.ts");
    }

    #[test]
    fn unknown_details_draw_nothing() {
        let result = json!({"details": {"arbitrary": []}});
        assert_eq!(
            subagent_events("call", &Map::new(), Some(&result), false, false),
            []
        );
    }

    #[test]
    fn the_current_tool_settles_in_place() {
        let progress = json!({"index": 0, "id": "scout-1", "agent": "scout", "task": "Inspect auth",
            "status": "running", "toolCount": 1, "currentTool": "read",
            "currentToolArgs": "auth.ts", "recentTools": [],
            "recentOutput": ["Second line", "First line"]});
        let start = json!({"details": {"progress": [progress], "results": []}});
        let mut done = progress.clone();
        done["status"] = json!("completed");
        done["currentTool"] = Value::Null;
        done["recentTools"] = json!([{"tool": "read", "args": "auth.ts", "endMs": 123}]);
        let end = json!({"details": {"progress": [done], "results": [
            {"index": 0, "id": "scout-1", "exitCode": 0, "output": "Found the handler"}]}});
        let mut events = subagent_events("task", &Map::new(), Some(&start), false, false);
        events.extend(subagent_events(
            "task",
            &Map::new(),
            Some(&end),
            true,
            false,
        ));
        let session = apply(&events);
        let row = tools_of(&session)[0];
        assert_eq!(
            (row.status.as_deref(), row.detail.as_deref()),
            (Some("completed"), Some("Found the handler"))
        );
        let tool_steps: Vec<(&str, Option<&str>)> = steps(row)
            .iter()
            .filter(|step| step.kind == AgentStepKind::Tool)
            .map(|step| (step.text.as_str(), step.status.as_deref()))
            .collect();
        assert_eq!(tool_steps, [("read auth.ts", Some("completed"))]);
        let message = steps(row)
            .iter()
            .find(|step| step.kind == AgentStepKind::Message)
            .map(|step| step.text.as_str());
        assert_eq!(message, Some("First line\nSecond line"));
    }

    #[test]
    fn a_background_run_stays_in_progress() {
        let result = json!({"details": {"async": {"state": "running"}, "results": [],
            "progress": [{"index": 0, "agent": "scout", "task": "Explore", "status": "running",
                          "toolCount": 0}]}});
        let events = subagent_events("task", &Map::new(), Some(&result), true, false);
        assert!(
            matches!(&events[0], HarnessEvent::ToolUpdated { status: Some(status), .. } if status == "in_progress"),
            "{events:?}"
        );
    }
}
