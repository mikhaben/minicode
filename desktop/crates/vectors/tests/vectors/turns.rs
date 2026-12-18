use super::*;

fn as_json<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

pub(super) fn set_some(out: &mut Value, name: &str, value: Option<Value>) {
    if let Some(value) = value {
        out[name] = value;
    }
}

fn shell_intent_json(intent: &ShellIntent) -> Value {
    let mut out = json!({ "verb": intent.verb.as_str() });
    set_some(
        &mut out,
        "path",
        intent.path.as_ref().map(|path| json!(path)),
    );
    set_some(
        &mut out,
        "query",
        intent.query.as_ref().map(|query| json!(query)),
    );
    set_some(
        &mut out,
        "startLine",
        intent.start_line.map(|line| json!(line)),
    );
    out
}

pub(super) fn tool_calls_shell_intent(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let command = text_field(input, "command")?;
        Ok(json!({
            "intent": infer_shell_intent(command).as_ref().map_or(Value::Null, shell_intent_json),
            "unwrapped": unwrap_shell_command(command),
        }))
    })
}

pub(super) fn tool_calls_compose_title(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let text = |name: &str| optional_text(input, name);
        let (kind, title, path, query, command, skill, cwd) = (
            text("kind")?,
            text("title")?,
            text("path")?,
            text("query")?,
            text("command")?,
            text("skill")?,
            text("cwd")?,
        );
        let preview_kind: Option<PreviewKind> = typed(&input["previewKind"], "preview kind")?;
        Ok(json!(compose_tool_title(ToolTitle {
            kind: kind.as_deref(),
            title: title.as_deref(),
            path: path.as_deref(),
            query: query.as_deref(),
            command: command.as_deref(),
            skill: skill.as_deref(),
            preview_kind,
            cwd: cwd.as_deref(),
        })))
    })
}

pub(super) fn tool_calls_words(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let value = text_field(input, "value")?;
        Ok(json!({
            "weak": is_weak_tool_title(value),
            "editVerb": edit_verb(value),
            "failed": is_failed_status(Some(value)),
        }))
    })
}

fn approval_json(approval: &ApprovalRequest) -> Result<Value, String> {
    let mut out = json!({
        "kind": "approval",
        "requestId": as_json(&approval.request_id)?,
        "title": approval.title,
    });
    set_some(
        &mut out,
        "runId",
        approval.run_id.as_ref().map(|run| json!(run)),
    );
    set_some(
        &mut out,
        "command",
        approval.command.as_ref().map(|command| json!(command)),
    );
    set_some(
        &mut out,
        "decided",
        approval
            .decided
            .map(|decided| as_json(&decided))
            .transpose()?,
    );
    Ok(out)
}

fn turn_request_json(request: &TurnRequest) -> Result<Value, String> {
    match request {
        TurnRequest::Approval(approval) => approval_json(approval),
        TurnRequest::Question { run_id, question } => {
            let mut out = json!({ "kind": "question", "question": as_json(question)? });
            set_some(&mut out, "runId", run_id.as_ref().map(|run| json!(run)));
            Ok(out)
        }
    }
}

pub(super) fn requests_approval_request(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let block: Block = typed(&input["block"], "block")?;
        let run_id = optional_text(input, "runId")?;
        approval_request(&block, run_id.as_deref(), text_field(input, "cwd")?)
            .as_ref()
            .map_or(Ok(Value::Null), approval_json)
    })
}

pub(super) fn requests_session(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let session: HostSession = typed(&input["session"], "host session")?;
        let list = |requests: Vec<Value>| Value::Array(requests);
        Ok(json!({
            "activeRun": active_run(&session),
            "approvals": list(approvals(&session).iter().map(approval_json).collect::<Result<_, _>>()?),
            "waiting": list(waiting_requests(&session).iter().map(turn_request_json).collect::<Result<_, _>>()?),
            "cancel": as_json(&plan_cancel(&session, false))?,
            "cancelAll": as_json(&plan_cancel(&session, true))?,
            "harness": as_json(&running_turn_harness(&session))?,
            "open": open_request(&session.session).as_ref().map_or(Ok(Value::Null), turn_request_json)?,
        }))
    })
}

fn pages_json(pages: &QuestionPages<String>) -> Value {
    json!({ "step": pages.step, "answers": pages.answers, "custom": pages.custom, "files": pages.files })
}

fn reply_json(reply: &QuestionAnswer<String>) -> Value {
    match reply {
        QuestionAnswer::Skipped => json!({ "kind": "skipped" }),
        QuestionAnswer::Answered {
            answers,
            custom,
            files,
        } => {
            let mut out = json!({ "kind": "answered", "answers": answers });
            set_some(
                &mut out,
                "custom",
                (!custom.is_empty()).then(|| json!(custom)),
            );
            set_some(&mut out, "files", (!files.is_empty()).then(|| json!(files)));
            out
        }
    }
}

pub(super) fn questions_pages(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let questions: Vec<UserQuestion> = input["questions"]
            .as_array()
            .ok_or("input.questions is not a list")?
            .iter()
            .map(|question| {
                let mut question = question.clone();
                question["prompt"] = json!("");
                typed(&question, "question")
            })
            .collect::<Result<_, _>>()?;
        let mut pages = QuestionPages::<String>::default();
        let mut steps = Vec::new();
        for action in input["actions"]
            .as_array()
            .ok_or("input.actions is not a list")?
        {
            let current = question_page(&questions, &pages).question.cloned();
            let question = || current.as_ref().ok_or("an action on no question");
            let mut reply = None;
            match text_field(action, "do")? {
                "back" => pages = previous_question_page(&questions, &pages),
                "choose" => {
                    pages =
                        choose_question_option(&pages, question()?, text_field(action, "option")?)
                }
                "write" => {
                    pages = write_question_answer(&pages, question()?, text_field(action, "text")?)
                }
                "attach" => {
                    let files: Vec<String> = typed(&action["files"], "file list")?;
                    pages = attach_question_files(&pages, question()?, files);
                }
                done => {
                    let moved = if done == "continue" {
                        continue_question_page(&questions, &pages)
                    } else {
                        skip_question_page(&questions, &pages)
                    };
                    match moved {
                        QuestionPageMove::Pages(next) => pages = next,
                        QuestionPageMove::Reply(answer) => reply = Some(answer),
                    }
                }
            }
            let page = question_page(&questions, &pages);
            steps.push(json!({
                "pages": pages_json(&pages),
                "page": {
                    "index": page.index,
                    "total": page.total,
                    "question": page.question.map(|question| question.id.clone()),
                    "last": page.last,
                    "ready": page.ready,
                },
                "reply": reply.as_ref().map_or(Value::Null, reply_json),
            }));
            if reply.is_some() {
                break;
            }
        }
        Ok(Value::Array(steps))
    })
}

pub(super) fn status_json(status: &WorkStatus) -> Value {
    json!({ "key": status.key, "label": status.label, "live": status.live, "wave": status.wave })
}

fn background_json(work: &BackgroundWork) -> Value {
    let mut out = match &work.tasks {
        BackgroundTasks::Titles(titles) => json!({ "tasks": titles }),
        BackgroundTasks::Count(count) => json!({ "tasks": count }),
    };
    set_some(&mut out, "agents", work.agents.map(|agents| json!(agents)));
    out
}

pub(super) fn background_input(input: &Value) -> Result<BackgroundWork, String> {
    let tasks = match &input["tasks"] {
        Value::Number(count) => {
            BackgroundTasks::Count(count.as_u64().ok_or("tasks is not a count")? as usize)
        }
        titles => BackgroundTasks::Titles(typed(titles, "task titles")?),
    };
    let agents = input["agents"].as_u64().map(|agents| agents as u32);
    Ok(BackgroundWork { tasks, agents })
}

fn turn_json(turn: &Turn) -> Result<Value, String> {
    let agent = match turn {
        Turn::User(user) => {
            let envelope = user.envelope.as_ref().map(|envelope| {
                let mut out = json!({
                    "kind": match envelope.kind { EnvelopeKind::Report => "report", EnvelopeKind::Message => "message" },
                    "from": envelope.from,
                    "body": envelope.body,
                });
                set_some(&mut out, "automation", envelope.automation.as_ref().map(|sender| json!({ "id": sender.id, "name": sender.name })));
                out
            });
            return Ok(json!({
                "kind": "user", "id": user.id, "local": user.local, "block": user.block.id,
                "copyText": user.copy_text, "noteBlockId": user.note_block_id, "envelope": envelope,
            }));
        }
        Turn::Agent(agent) => agent,
    };
    let parts: Vec<Value> = agent
        .parts
        .iter()
        .map(|part| match part {
            ReplyPart::Markdown {
                id,
                text,
                streaming,
            } => {
                json!({ "kind": "markdown", "id": id, "text": text, "streaming": streaming })
            }
            ReplyPart::Tasks { id, .. } => json!({ "kind": "tasks", "id": id }),
            ReplyPart::Image { id, .. } => json!({ "kind": "image", "id": id }),
            ReplyPart::Visual { id, .. } => json!({ "kind": "visual", "id": id }),
        })
        .collect();
    let ids = |blocks: &[std::sync::Arc<Block>]| -> Vec<String> {
        blocks.iter().map(|block| block.id().to_owned()).collect()
    };
    let error = agent.error.as_ref().map(|error| {
        let mut out = json!({ "message": error.message });
        set_some(
            &mut out,
            "detail",
            error.detail.as_ref().map(|detail| json!(detail)),
        );
        set_some(&mut out, "at", error.at.map(|at| json!(at)));
        set_some(
            &mut out,
            "startTimedOut",
            error.start_timed_out.then_some(json!(true)),
        );
        out
    });
    let notices: Vec<Value> = agent
        .notices
        .iter()
        .map(|notice| {
            let kind = match notice.kind {
                TurnNoticeKind::Interrupt => "interrupt",
                TurnNoticeKind::Error => "error",
            };
            let mut out =
                json!({ "id": notice.id, "kind": kind, "text": notice.text, "at": notice.at });
            set_some(
                &mut out,
                "startTimedOut",
                notice.start_timed_out.then_some(json!(true)),
            );
            out
        })
        .collect();
    Ok(json!({
        "kind": "agent",
        "id": agent.id,
        "state": match agent.state {
            TurnViewState::Running => "running",
            TurnViewState::Done => "done",
            TurnViewState::Stopped => "stopped",
            TurnViewState::Failed => "failed",
        },
        "continuation": agent.continuation,
        "continues": agent.continues,
        "harness": as_json(&agent.harness)?,
        "model": agent.model,
        "modelName": agent.model_name,
        "startedAt": agent.started_at,
        "durationMs": agent.duration_ms,
        "runId": agent.run_id,
        "user": agent.user.as_ref().map(|user| user.id.clone()),
        "parts": parts,
        "streaming": agent.streaming,
        "copyText": agent.copy_text,
        "noteBlockId": agent.note_block_id,
        "request": agent.request.as_ref().map_or(Ok(Value::Null), turn_request_json)?,
        "requestOpen": agent.request_open,
        "background": agent.background.as_ref().map(background_json),
        "wake": as_json(&agent.wake)?,
        "limit": as_json(&agent.limit)?,
        "retry": agent.retry,
        "error": error,
        "notices": notices,
        "authRequired": agent.auth_required,
        "compact": agent.compact,
        "blocks": ids(&agent.blocks),
        "workBlocks": agent.work_blocks.as_deref().map(ids),
        "status": status_json(&turn_status(agent)),
    }))
}

fn protocol_round_trip<T: serde::de::DeserializeOwned + serde::Serialize>(
    value: &mut Value,
    what: &str,
) -> Result<(), String> {
    if !value.is_null() {
        *value = as_json(&typed::<T>(value, what)?)?;
    }
    Ok(())
}

pub(super) fn attachments_describe(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let name = text_field(input, "name")?;
        let mime_type = text_field(input, "mimeType")?;
        let size = input["size"].as_u64().ok_or("size is not a whole number")?;
        Ok(json!({
            "mime": attachment_mime(name, Some(mime_type)),
            "category": attachment_category(name, mime_type).name(),
            "meta": attachment_meta(name, size),
        }))
    })
}

pub(super) fn blobs_read(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let pages: Vec<minicode_protocol::blobs::BlobReadResult> = typed(&input["pages"], "pages")?;
        let mut read = BlobRead::new("shot", input["size"].as_u64());
        let mut pages = pages.iter();
        loop {
            let Some(page) = pages.next() else {
                return Ok(json!({ "error": "no page left" }));
            };
            match read.accept(page) {
                Err(error) => return Ok(json!({ "error": error })),
                Ok(BlobStep::Next { .. }) => {}
                Ok(BlobStep::Done(blob)) => {
                    return Ok(json!({
                        "name": blob.name,
                        "mimeType": blob.mime_type,
                        "size": blob.size,
                        "bytes": blob.bytes,
                    }));
                }
            }
        }
    })
}

pub(super) fn session_turns_compaction_line(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let mut block = json!({
            "role": "user", "id": "compact", "text": "/compact",
            "compaction": { "origin": input["origin"] },
        });
        if let Some(state) = input.get("state") {
            block["turn"] = json!({ "runId": "run", "state": state });
        }
        let block: minicode_protocol::sessions::UserBlock = typed(&block, "compaction block")?;
        Ok(json!(compaction_line(&block, flag(input, "live")?)))
    })
}

pub(super) fn session_turns_group(cases: &Value) -> Result<(), String> {
    typed_cases_omitting(
        cases,
        &[("output.turns[].limit.resumeAtReset", "false")],
        |output| {
            let mut output = output.clone();
            for turn in output["turns"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .filter(|turn| turn["kind"] == "agent")
            {
                protocol_round_trip::<minicode_protocol::sessions::UsageLimit>(
                    &mut turn["limit"],
                    "usage limit",
                )?;
                protocol_round_trip::<minicode_protocol::sessions::Wake>(
                    &mut turn["wake"],
                    "wake",
                )?;
                if turn["request"]["kind"] == "question" {
                    protocol_round_trip::<minicode_protocol::sessions::PendingQuestion>(
                        &mut turn["request"]["question"],
                        "question",
                    )?;
                }
            }
            if output["open"]["kind"] == "question" {
                protocol_round_trip::<minicode_protocol::sessions::PendingQuestion>(
                    &mut output["open"]["question"],
                    "question",
                )?;
            }
            Ok(output)
        },
        |input| {
            let session: minicode_protocol::sessions::Session =
                typed(&input["session"], "session")?;
            let turns = group_turns(&session.blocks, &session, None);
            Ok(json!({
                "turns": turns.list().iter().map(turn_json).collect::<Result<Vec<_>, _>>()?,
                "open": open_turn_request(turns.list()).map_or(Ok(Value::Null), turn_request_json)?,
            }))
        },
    )
}

pub(super) fn work_status_status(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let blocks: Vec<std::sync::Arc<Block>> = typed(&input["blocks"], "blocks")?;
        let items = work_items_of_blocks(&blocks);
        let background = match &input["background"] {
            Value::Null => None,
            work => Some(background_input(work)?),
        };
        Ok(json!({
            "summary": work_summary_line(&items, false),
            "liveSummary": work_summary_line(&items, true),
            "settled": status_json(&work_status(&items, false, false, None)),
            "live": status_json(&work_status(&items, true, flag(input, "question")?, background.as_ref())),
        }))
    })
}

pub(super) fn work_status_background(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(status_json(&background_wait_status(&background_input(
            input,
        )?)))
    })
}

pub(super) fn work_status_wake(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(wake_line(
            &typed::<minicode_protocol::sessions::Wake>(input, "wake")?
        )))
    })
}

pub(super) fn minibot_turn_errors(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let value: HostSession = typed(&input["value"], "host session")?;
        let retryable = retryable_turn_id(Some(&value), flag(input, "ready")?);
        let turns = group_turns(&value.session.blocks, &value.session, None);
        let cards: Vec<Value> = turns
            .list()
            .iter()
            .filter_map(|turn| match turn {
                Turn::Agent(agent) => Some(agent),
                Turn::User(_) => None,
            })
            .map(|agent| {
                let card = turn_error_card(agent, retryable).map(|card| {
                    json!({
                        "notSent": card.not_sent, "title": card.title, "message": card.message,
                        "detail": card.detail, "startTimedOut": card.start_timed_out, "retry": card.retry,
                    })
                });
                json!({ "id": agent.id, "card": card })
            })
            .collect();
        Ok(json!({ "retryableId": retryable, "cards": cards }))
    })
}

pub(super) fn minibot_queued(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let session: minicode_protocol::sessions::Session = typed(
            &json!({
                "id": "home", "cwd": "/synthetic", "title": "Mini", "harness": "claude",
                "model": "claude:sonnet-5", "modelSettings": {}, "runtimeMode": "supervised",
                "busy": input["busy"], "queueStatus": input.get("queueStatus"),
                "uncertainQueueIds": input.get("uncertainQueueIds").cloned().unwrap_or(json!([])),
            }),
            "session",
        )?;
        let message: minicode_protocol::sessions::QueuedMessage =
            typed(&input["message"], "queued message")?;
        let paused = input["queueStatus"] == "paused";
        let copy = queued_message_copy(&message, paused);
        let automation = queued_automation(&message, &session).map(|automation| {
            let mut shown = json!({
                "name": automation.name,
                "body": automation.body,
                "discardable": automation.discardable,
            });
            if let Some(note) = automation.note {
                shown["note"] = json!(note);
            }
            shown
        });
        Ok(json!({
            "copy": { "text": copy.text, "note": copy.note },
            "automation": automation,
            "steer": agent_steers(&message, &session),
            "report": agent_receipts(&message.agent_messages).is_some(),
        }))
    })
}

pub(super) fn minibot_session_tone(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let id = input.as_str().ok_or("the input is not a session id")?;
        Ok(json!(format!("t{}", session_tone(id) + 1)))
    })
}

pub(super) fn minibot_first_unread(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let mut session: minicode_protocol::sessions::Session = typed(
            &json!({
                "id": "home", "cwd": "/synthetic", "title": "Mini", "harness": "claude",
                "model": "claude:sonnet-5", "modelSettings": {}, "runtimeMode": "supervised",
            }),
            "session",
        )?;
        session.blocks = typed(&input["blocks"], "blocks")?;
        let turns = group_turns(&session.blocks, &session, None);
        Ok(json!(
            first_unread_turn(turns.list(), input["seenAt"].as_i64()).map(Turn::id)
        ))
    })
}

pub(super) fn minibot_full_disk_access(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let report: minicode_protocol::backend::PermissionsReport =
            typed(&input["report"], "permissions report")?;
        let machine = text_field(input, "machine")?;
        let guide = full_disk_access_guide(&report, machine)
            .map(|guide| json!({ "holder": guide.holder, "path": guide.path, "text": guide.text }));
        Ok(json!({ "guide": guide, "unread": full_disk_access_unread(machine, "timed out") }))
    })
}
