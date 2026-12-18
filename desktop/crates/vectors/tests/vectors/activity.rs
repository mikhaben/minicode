use super::*;

fn step_json(step: &ActivityStep) -> Value {
    let kind = match step.kind {
        ActivityKind::Read => "read",
        ActivityKind::Search => "search",
        ActivityKind::Edit => "edit",
        ActivityKind::Run => "run",
        ActivityKind::Web => "web",
        ActivityKind::Agent => "agent",
        ActivityKind::Thinking => "thinking",
        ActivityKind::Other => "other",
    };
    let mut out = json!({
        "id": step.id, "kind": kind, "title": step.title, "status": step.status,
        "failed": step.failed, "active": step.active,
    });
    set_some(
        &mut out,
        "detail",
        step.detail.as_ref().map(|detail| json!(detail)),
    );
    out
}

fn group_json(group: &ActivityGroup) -> Value {
    json!({
        "id": group.id, "steps": group.steps.iter().map(step_json).collect::<Vec<_>>(),
        "summary": group.summary, "failed": group.failed,
    })
}

pub(super) fn activity_groups_vector(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let blocks: Vec<std::sync::Arc<Block>> = typed(&input["blocks"], "blocks")?;
        Ok(json!(
            activity_groups(&blocks, flag(input, "running")?)
                .iter()
                .map(group_json)
                .collect::<Vec<_>>()
        ))
    })
}

pub(super) fn optional_typed<T: serde::de::DeserializeOwned>(
    value: &Value,
    what: &str,
) -> Result<Option<T>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        typed(value, what).map(Some)
    }
}

fn fields_input(row: &Value) -> Result<AgentStatusFields, String> {
    Ok(AgentStatusFields {
        status: optional_typed(&row["status"], "status")?,
        needs_input: row["needsInput"].as_bool().unwrap_or(false),
        attention: optional_typed(&row["attention"]["kind"], "attention kind")?,
        latest_turn: optional_typed(&row["latestTurn"], "latest turn")?,
        sending: row["sending"].as_bool().unwrap_or(false),
        background_tasks: row["backgroundTasks"].as_u64().unwrap_or(0) as usize,
        background_agents: row["backgroundAgents"].as_u64().map(|agents| agents as u32),
        archived: row["archived"].as_bool().unwrap_or(false),
        archived_by: optional_typed(&row["archivedBy"], "actor")?,
        archived_at: row["archivedAt"].as_i64(),
        last_user_change: optional_typed(&row["lastUserChange"], "last user change")?,
        tombstone: optional_typed(&row["tombstone"], "tombstone")?,
    })
}

fn row_state_json(state: &AgentRowStatus) -> Value {
    let mut out = match state {
        AgentRowStatus::Running { .. } => json!({ "kind": "running" }),
        AgentRowStatus::Sending { label } => json!({ "kind": "sending", "label": label }),
        AgentRowStatus::Background { label, working, .. } => {
            json!({ "kind": "background", "label": label, "working": working })
        }
        AgentRowStatus::Waiting { label } => json!({ "kind": "waiting", "label": label }),
        AgentRowStatus::Ended {
            outcome,
            label,
            failed,
        } => {
            json!({ "kind": "ended", "outcome": outcome.as_str(), "label": label, "failed": failed })
        }
        AgentRowStatus::Sub { label, waiting } => {
            json!({ "kind": "sub", "label": label, "waiting": waiting })
        }
        AgentRowStatus::None => json!({ "kind": "none" }),
    };
    if let AgentRowStatus::Running { tag } | AgentRowStatus::Background { tag, .. } = state {
        set_some(&mut out, "tag", tag.as_ref().map(|tag| json!(tag)));
    }
    out
}

fn work_input(value: &Value) -> Result<WorkStatus, String> {
    Ok(WorkStatus {
        key: text_field(value, "key")?.to_owned(),
        label: text_field(value, "label")?.to_owned(),
        live: flag(value, "live")?,
        wave: flag(value, "wave")?,
    })
}

pub(super) fn agent_rows_status(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let row = fields_input(&input["row"])?;
        let followed = match &input["followed"] {
            Value::Null => None,
            followed => Some(FollowedAgentStatus {
                turn: match &followed["turn"] {
                    Value::Null => None,
                    turn => Some(work_input(turn)?),
                },
                background: match &followed["background"] {
                    Value::Null => None,
                    work => Some(background_input(work)?),
                },
            }),
        };
        let live = agent_live_status(&row, followed.as_ref());
        Ok(json!({ "state": row_state_json(&live.state), "work": status_json(&live.work) }))
    })
}

pub(super) fn agent_rows_time(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let time = agent_row_time(
            &fields_input(&input["row"])?,
            input["row"]["createdAt"].as_i64(),
        );
        let mut out = json!({});
        if let Some(at) = time.at {
            out["at"] = json!(at);
        }
        if let Some(worked_ms) = time.worked_ms {
            out["workedMs"] = json!(worked_ms);
        }
        Ok(out)
    })
}

pub(super) fn agents_chain_label(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let rows = input["rows"]
            .as_array()
            .ok_or("rows")?
            .iter()
            .map(|row| AgentTreeRow {
                id: row["id"].as_str().unwrap_or_default().to_owned(),
                title: row["title"].as_str().unwrap_or_default().to_owned(),
                created_at: 0,
                parent_session_id: row["parentSessionId"].as_str().map(str::to_owned),
                mascot: None,
                cwd: String::new(),
                project_id: None,
                harness: None,
                fields: AgentStatusFields::default(),
            })
            .collect::<Vec<_>>();
        let root = input["rootId"].as_str().ok_or("rootId")?;
        let session = input["sessionId"].as_str().ok_or("sessionId")?;
        Ok(json!(chain_label(&rows, root, session)))
    })
}

pub(super) fn agents_aggregate_row_status(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let summaries = input["rows"]
            .as_array()
            .ok_or("rows")?
            .iter()
            .map(summary)
            .collect::<Result<Vec<_>, _>>()?;
        let rows = summaries
            .iter()
            .map(|row| AgentTreeRow::of_summary(row.id.clone(), row))
            .collect::<Vec<_>>();
        let root = input["rootId"].as_str().ok_or("rootId")?;
        let extra: Vec<String> = typed(&input["extra"], "extra")?;
        let own = summaries
            .iter()
            .find(|row| row.id == root)
            .map(session_row_status)
            .unwrap_or(SessionRowStatus::Idle);
        Ok(json!(
            aggregate_row_status(&rows, root, &extra, own).as_str()
        ))
    })
}

pub(super) fn view_json(view: &AgentStatusView) -> Value {
    let kind = match view.kind {
        AgentStatusKind::Running => "running",
        AgentStatusKind::Sending => "sending",
        AgentStatusKind::Background => "background",
        AgentStatusKind::Waiting => "waiting",
        AgentStatusKind::Ended => "ended",
        AgentStatusKind::Quiet => "quiet",
    };
    let tone = match view.tone {
        AgentTone::Run => "run",
        AgentTone::Background => "background",
        AgentTone::Need => "need",
        AgentTone::Done => "done",
        AgentTone::Failed => "failed",
        AgentTone::Stopped => "stopped",
        AgentTone::Quiet => "quiet",
    };
    json!({
        "kind": kind, "work": status_json(&view.work), "tone": tone,
        "outcome": view.outcome.map(|outcome| outcome.as_str()), "tag": view.tag,
    })
}

pub(super) fn minibot_agent_receipts(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let messages: Vec<minicode_protocol::sessions::AgentMessage> = typed(
            &input.get("agentMessages").cloned().unwrap_or(json!([])),
            "agent messages",
        )?;
        Ok(match agent_receipts(&messages) {
            None => Value::Null,
            Some(receipts) => receipts
                .iter()
                .map(|receipt| {
                    json!({
                        "sessionId": receipt.session_id,
                        "title": receipt.title,
                        "mascot": {
                            "shape": receipt.mascot.shape,
                            "color": format!("#{:06X}", minicode_theme::FACE_COLORS[receipt.mascot.color]),
                        },
                        "view": view_json(&receipt.view),
                        "body": receipt.body,
                        "copyText": receipt.copy_text,
                    })
                })
                .collect(),
        })
    })
}

pub(super) fn minibot_background_output(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let blocks: Vec<std::sync::Arc<minicode_protocol::sessions::Block>> =
            typed(&input["blocks"], "blocks")?;
        let native: Option<Vec<minicode_protocol::sessions::NativeAgent>> =
            optional_typed(&input["nativeAgents"], "native agents")?;
        let id = text_field(input, "blockId")?;
        Ok(match background_output(&blocks, native.as_deref(), id) {
            None => Value::Null,
            Some(output) => json!({
                "id": output.step.id,
                "title": output.step.title,
                "detail": output.step.detail,
                "context": output.context,
                "hasOutput": output.has_output(),
                "output": output.output,
            }),
        })
    })
}

pub(super) fn minibot_turn_activity(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let session: minicode_protocol::sessions::Session = typed(&input["session"], "session")?;
        let native: Option<Vec<minicode_protocol::sessions::NativeAgent>> =
            optional_typed(&input["nativeAgents"], "native agents")?;
        let turns = group_turns(&session.blocks, &session, None);
        let out: Vec<Value> = turns
            .list()
            .iter()
            .filter_map(|turn| match turn {
                Turn::Agent(agent) => Some(agent),
                Turn::User(_) => None,
            })
            .map(|agent| {
                let activity = turn_activity(agent, native.as_deref());
                let entries: Vec<Value> = activity
                    .entries
                    .iter()
                    .map(|entry| match entry {
                        TurnEntry::Part(part) => json!({ "kind": "part", "id": match part {
                            ReplyPart::Markdown { id, .. } | ReplyPart::Tasks { id, .. } | ReplyPart::Image { id, .. } | ReplyPart::Visual { id, .. } => id,
                        } }),
                        TurnEntry::Batch(batch) => json!({ "kind": "batch", "batch": {
                            "id": batch.id, "summary": batch.summary, "failed": batch.failed,
                            "steps": batch.steps.iter().map(step_json).collect::<Vec<_>>(),
                        } }),
                        TurnEntry::Background(row) => json!({ "kind": "background", "row": {
                            "id": row.id, "title": row.title,
                            "state": match row.state {
                                minicode_app_client::rules::work_status::CallState::Pending => "pending",
                                minicode_app_client::rules::work_status::CallState::Accepted => "accepted",
                                minicode_app_client::rules::work_status::CallState::Rejected => "rejected",
                            },
                            "view": view_json(&row.view),
                        } }),
                    })
                    .collect();
                json!({
                    "id": agent.id, "entries": entries, "status": view_json(&activity.status),
                    "live": activity.live.as_ref().map(|steps| steps.iter().map(step_json).collect::<Vec<_>>()),
                })
            })
            .collect();
        Ok(json!(out))
    })
}

pub(super) fn minibot_session_agent_status(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let row = fields_input(&input["row"])?;
        let session: minicode_protocol::sessions::Session = typed(&input["session"], "session")?;
        let turns = group_turns(&session.blocks, &session, None);
        let kind = row_state_json(&agent_row_status(&row))["kind"].clone();
        Ok(
            json!({ "row": kind, "view": view_json(&session_agent_status(&row, &session, turns.list())) }),
        )
    })
}

pub(super) fn minibot_conversation_status(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let row = if input["row"].is_object() {
            Some(fields_input(&input["row"])?)
        } else {
            None
        };
        let value: Option<minicode_protocol::sessions::HostSession> =
            optional_typed(&input["value"], "host session")?;
        let turns = value
            .as_ref()
            .map(|value| {
                group_turns(&value.session.blocks, &value.session, None)
                    .list()
                    .clone()
            })
            .unwrap_or_default();
        Ok(view_json(&conversation_status(
            row.as_ref(),
            value.as_ref(),
            &turns,
        )))
    })
}

fn work_kind_name(kind: WorkKind) -> &'static str {
    match kind {
        WorkKind::Research => "research",
        WorkKind::Edit => "edit",
        WorkKind::Run => "run",
        WorkKind::Agent => "agent",
        WorkKind::Other => "other",
    }
}

fn phase_kind_name(kind: PhaseKind) -> &'static str {
    match kind {
        PhaseKind::Work(kind) => work_kind_name(kind),
        PhaseKind::Think => "think",
        PhaseKind::Note => "note",
    }
}

fn block_ids(blocks: &[std::sync::Arc<Block>]) -> Vec<&str> {
    blocks.iter().map(|block| block.id()).collect()
}

fn turn_item_json(item: &TurnItem) -> Value {
    match item {
        TurnItem::Block(block) => json!({ "type": "block", "ids": [block.id()] }),
        TurnItem::Activity(blocks) => json!({ "type": "activity", "ids": block_ids(blocks) }),
        TurnItem::Subagents(blocks) => json!({ "type": "subagents", "ids": block_ids(blocks) }),
    }
}

fn index_json(index: Option<usize>) -> Value {
    index.map_or(json!(-1), |index| json!(index))
}

fn phases_json(blocks: &[std::sync::Arc<Block>], live: bool) -> Value {
    json!(
        build_activity_phases(blocks)
            .iter()
            .map(|phase| json!({
                "id": phase.id,
                "kind": phase_kind_name(phase.kind),
                "headline": phase.headline.as_ref().map(|block| block.id()),
                "steps": block_ids(&phase.steps),
                "title": activity_phase_title(phase, live),
            }))
            .collect::<Vec<_>>()
    )
}

pub(super) fn turn_items_turn(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let blocks: Vec<std::sync::Arc<Block>> = typed(&input["blocks"], "blocks")?;
        let settled = flag(input, "settled")?;
        let live = !settled;
        let items = group_turn_items(&blocks, settled);
        let steps: Vec<std::sync::Arc<Block>> = blocks
            .iter()
            .filter(|block| !matches!(block.as_ref(), Block::User(_)))
            .cloned()
            .collect();
        Ok(json!({
            "items": items.iter().map(turn_item_json).collect::<Vec<_>>(),
            "compaction": compaction_turn_items(&items).iter().map(turn_item_json).collect::<Vec<_>>(),
            "initialThinking": index_json(initial_thinking_index(&items)),
            "lastActivity": index_json(last_activity_index(&items)),
            "stillRunning": activity_still_running(&blocks),
            "status": status_json(&turn_work_status(&blocks, live, false, None)),
            "activities": items
                .iter()
                .filter_map(|item| match item {
                    TurnItem::Activity(blocks) => Some(json!({
                        "phases": phases_json(blocks, live),
                    })),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            "steps": phases_json(&steps, live),
        }))
    })
}

pub(super) fn call_state_name(state: CallState) -> &'static str {
    match state {
        CallState::Pending => "pending",
        CallState::Accepted => "accepted",
        CallState::Rejected => "rejected",
    }
}

fn tool_call_display_json(display: &ToolCallDisplay) -> Value {
    let mut out = json!({
        "fileName": display.file_name,
        "isFile": display.is_file,
        "previewMatchesFile": display.preview_matches_file,
    });
    for (key, value) in [
        ("action", &display.action),
        ("target", &display.target),
        ("filePath", &display.file_path),
    ] {
        if let Some(value) = value {
            out[key] = json!(value);
        }
    }
    out
}

pub(super) fn turn_items_tool_call(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let block: Block = typed(&input["block"], "block")?;
        let cwd = input["cwd"].as_str();
        let label = tool_call_label(&block, cwd);
        let display = resolve_tool_call_display(&label, tool_preview(&block), cwd, None);
        Ok(json!({
            "label": label,
            "state": call_state_name(tool_call_state(&block)),
            "hidden": is_hidden_tool(&block),
            "subagent": is_subagent_block(&block),
            "category": work_kind_name(tool_category(&block)),
            "display": tool_call_display_json(&display),
        }))
    })
}
