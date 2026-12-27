use serde_json::{Map, Value, json};

use crate::contract::AgentFailure;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::agent::AgentErrorCode;
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, Block, QueuedMessage, Session, UserBlock,
};
use minicode_sessions::errors::NO_AGENT_TURN;

pub(crate) const PROMPT_CHARS: u64 = 240_000;

const READ_LIMIT: i64 = 3;

const READ_CHARS: (i64, i64, i64) = (1_200, 200, 6_000);

pub(crate) const TITLE_CHARS: usize = 200;

pub(crate) const FOLDER_NAME_CHARS: usize = 100;

pub(crate) fn prompt(value: Option<&Value>) -> Result<String, AgentFailure> {
    let text = value
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty() && !text.contains('\0'))
        .ok_or_else(|| {
            AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "prompt must be nonempty text of at most 240000 characters",
            )
        })?;
    let chars = u64::try_from(text.chars().count()).unwrap_or(u64::MAX);
    if chars > PROMPT_CHARS {
        return Err(AgentFailure::new(
            AgentErrorCode::Limit,
            format!("The prompt is too long: agent_prompt_chars={PROMPT_CHARS}, asked for {chars}"),
        ));
    }
    if starts_mode_command(text) {
        return Err(AgentFailure::new(
            AgentErrorCode::Forbidden,
            "Agent prompts cannot set an agent mode",
        ));
    }
    Ok(text.to_owned())
}

fn starts_mode_command(text: &str) -> bool {
    let Some(command) = text.trim_start().strip_prefix('/') else {
        return false;
    };
    let word_end = command
        .find(|c: char| c.is_whitespace())
        .unwrap_or(command.len());
    matches!(
        command[..word_end].to_ascii_lowercase().as_str(),
        "operator" | "orchestrate" | "agent"
    )
}

fn has_delivery_id(messages: &[AgentMessage]) -> bool {
    messages.iter().any(|message| message.delivery_id.is_some())
}

fn undispatched_user_block(user: &UserBlock) -> bool {
    user.dispatched_at.is_none()
        && user.accepted_at.is_none()
        && user.turn.as_ref().is_none_or(|turn| {
            turn.dispatched_at.is_none() && turn.accepted_at.is_none() && turn.ended_at.is_none()
        })
}

fn report_only_user_block(user: &UserBlock) -> bool {
    user.attachments.is_empty()
        && user.note_card.is_none()
        && user.ci_context.is_none()
        && user.wake.is_none()
}

fn report_only_queued(entry: &QueuedMessage) -> bool {
    entry.attachments.is_empty()
        && entry.note_card.is_none()
        && entry.ci_context.is_none()
        && entry.wake.is_none()
}

pub(crate) fn needs_unread_sanitization(session: &Session) -> bool {
    session
        .queued_messages
        .iter()
        .any(|entry| has_delivery_id(&entry.agent_messages))
        || session.blocks.iter().any(|block| {
            matches!(&**block, Block::User(user)
                if undispatched_user_block(user) && has_delivery_id(&user.agent_messages))
        })
}

pub(crate) fn sanitize_unread_session(
    conn: &rusqlite::Connection,
    session: &mut Session,
) -> Result<(), rusqlite::Error> {
    let store = crate::store::AgentStore::new(conn);
    let recipient = session.id.clone();

    let mut sanitized_queue = Vec::with_capacity(session.queued_messages.len());
    for mut entry in std::mem::take(&mut session.queued_messages) {
        if has_delivery_id(&entry.agent_messages) {
            let mut kept = Vec::with_capacity(entry.agent_messages.len());
            for message in &entry.agent_messages {
                if store.report_still_deliverable(&recipient, message)? {
                    kept.push(message.clone());
                }
            }
            if kept.is_empty() && report_only_queued(&entry) {
                continue;
            }
            if kept != entry.agent_messages {
                entry.text = minicode_sessions::agents::reports::delivery_text(&kept);
                entry.agent_messages = kept;
            }
        }
        sanitized_queue.push(entry);
    }
    session.queued_messages = sanitized_queue;

    let mut sanitized_blocks = Vec::with_capacity(session.blocks.len());
    for block in std::mem::take(&mut session.blocks) {
        if let Block::User(user) = &*block
            && undispatched_user_block(user)
            && has_delivery_id(&user.agent_messages)
        {
            let mut kept = Vec::with_capacity(user.agent_messages.len());
            for message in &user.agent_messages {
                if store.report_still_deliverable(&recipient, message)? {
                    kept.push(message.clone());
                }
            }
            if kept.is_empty() && report_only_user_block(user) {
                continue;
            }
            if kept != user.agent_messages {
                let mut updated = user.clone();
                updated.text = minicode_sessions::agents::reports::delivery_text(&kept);
                updated.agent_messages = kept;
                sanitized_blocks.push(std::sync::Arc::new(Block::User(updated)));
                continue;
            }
        }
        sanitized_blocks.push(block);
    }
    session.blocks = sanitized_blocks;
    Ok(())
}

pub(crate) fn conversation_page(
    session: &Session,
    input: &Map<String, Value>,
) -> Result<Value, AgentFailure> {
    let invalid = |message: &str| AgentFailure::new(AgentErrorCode::InvalidInput, message);
    let limit = input
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(READ_LIMIT);
    if limit > READ_LIMIT {
        return Err(AgentFailure::new(
            AgentErrorCode::Limit,
            format!(
                "Use --before <nextBefore> for older turns: sessions_read_limit={READ_LIMIT}, asked for {limit}"
            ),
        ));
    }
    if limit < 1 {
        return Err(invalid(&format!(
            "limit must be 1 to {READ_LIMIT}, asked for {limit}"
        )));
    }
    let (default, least, most) = READ_CHARS;
    let max_chars = input
        .get("maxChars")
        .and_then(Value::as_i64)
        .unwrap_or(default);
    if !(least..=most).contains(&max_chars) {
        return Err(invalid("maxChars must be an integer from 200 to 6000"));
    }
    let (limit, max_chars) = (limit as usize, max_chars as usize);
    if let Some(delivery) = input.get("deliveryId").and_then(Value::as_str) {
        if input.contains_key("limit") || input.contains_key("before") {
            return Err(invalid("Use --offset and --maxChars to page a report"));
        }
        let offset = usize::try_from(input.get("offset").and_then(Value::as_i64).unwrap_or(0))
            .map_err(|_| invalid("offset must be zero or greater"))?;
        let found = session
            .blocks
            .iter()
            .filter_map(|block| match &**block {
                Block::User(user) => Some(user.agent_messages.as_slice()),
                _ => None,
            })
            .chain(
                session
                    .queued_messages
                    .iter()
                    .map(|q| q.agent_messages.as_slice()),
            )
            .find(|group| {
                group
                    .iter()
                    .any(|m| m.to == session.id && m.delivery_id.as_deref() == Some(delivery))
            });
        let messages = found.ok_or_else(|| {
            AgentFailure::new(
                AgentErrorCode::NotFound,
                "Report was not found in this session",
            )
        })?;
        let rendered = minicode_transcript::agent_app::agent_turn_text(messages);
        let total = rendered.chars().count();
        if offset > total {
            return Err(invalid(&format!(
                "offset is past the end of this {total}-character report"
            )));
        }
        let page: String = rendered.chars().skip(offset).take(max_chars).collect();
        let next = offset + page.chars().count();
        return Ok(
            json!({"deliveryId":delivery,"text":page,"offset":offset,"totalChars":total,"nextOffset":(next<total).then_some(next)}),
        );
    }
    if input.contains_key("offset") {
        return Err(invalid("--offset needs --deliveryId"));
    }
    let mut exchanges: Vec<(&str, &str, Vec<&str>)> = Vec::new();
    for block in &session.blocks {
        match &**block {
            Block::User(user) if !user.draft => {
                exchanges.push((user.id.as_str(), user.text.as_str(), Vec::new()));
            }
            Block::Assistant(assistant) if !assistant.text.trim().is_empty() => {
                if let Some((_, _, replies)) = exchanges.last_mut() {
                    replies.push(assistant.text.as_str());
                }
            }
            _ => {}
        }
    }
    let end = match input.get("before").and_then(Value::as_str) {
        Some(before) => exchanges
            .iter()
            .position(|(id, _, _)| *id == before)
            .ok_or_else(|| invalid("before is not a turn ID in this session"))?,
        None => exchanges.len(),
    };
    let start = end.saturating_sub(limit);
    let selected = &exchanges[start..end];
    let turns: Vec<Value> = selected
        .iter()
        .map(|(id, user, replies)| {
            json!({
                "turnId": id,
                "user": capped(user, max_chars),
                "assistant": replies.last().map(|reply| capped(reply, max_chars)),
                "earlierAssistantMessages": replies.len().saturating_sub(1),
            })
        })
        .collect();
    let next_before = selected.first().filter(|_| start > 0).map(|(id, _, _)| *id);
    let has_draft = session
        .blocks
        .iter()
        .any(|block| matches!(&**block, Block::User(user) if user.draft));
    Ok(json!({
        "sessionId": session.id,
        "title": session.title,
        "busy": session.busy,
        "hasDraft": has_draft,
        "turns": turns,
        "nextBefore": next_before,
    }))
}

fn capped(text: &str, max_chars: usize) -> Value {
    let trimmed = text.trim();
    let cut: String = trimmed.chars().take(max_chars).collect();
    let truncated = cut.len() < trimmed.len();
    json!({ "text": cut, "truncated": truncated })
}

pub(crate) fn delivered(session: &Session, from: &str) -> u64 {
    let from_caller = |messages: &[AgentMessage]| {
        messages.iter().any(|message| {
            message.from == from
                && matches!(
                    message.kind,
                    AgentMessageKind::Task | AgentMessageKind::Message
                )
        })
    };
    let sent = session.blocks.iter().filter(
        |block| matches!(&***block, Block::User(user) if from_caller(&user.agent_messages)),
    );
    let queued = session
        .queued_messages
        .iter()
        .filter(|message| from_caller(&message.agent_messages));
    u64::try_from(sent.count() + queued.count()).unwrap_or(u64::MAX)
}

pub(crate) fn runtime_modes() -> Value {
    json!([
        {
            "id": "supervised",
            "label": "Supervised",
            "description": "Ask before commands and file changes.",
        },
        {
            "id": "auto-accept-edits",
            "label": "Auto-accept edits",
            "description": "Auto-approve edits, ask before other actions.",
        },
        {
            "id": "auto",
            "label": "Auto",
            "description": "An AI reviewer can approve or deny actions.",
        },
        {
            "id": "full-access",
            "label": "Full access",
            "description": "Allow commands, edits, and supported MCP confirmations in non-plan \
                            turns without prompts.",
        },
    ])
}

pub(crate) const NOTE_BODY_CHARS: usize = 240_000;

const NOTE_PREVIEW_CHARS: usize = 400;

const NOTE_TITLE_CHARS: usize = 200;

pub(crate) fn valid_note_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(crate) fn note_preview(body: &str) -> String {
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in body.trim().split('\n') {
        if line.trim().is_empty() {
            if !current.is_empty() {
                paragraphs.push(current.join(" "));
                current.clear();
            }
        } else {
            current.extend(line.split_whitespace());
        }
    }
    if !current.is_empty() {
        paragraphs.push(current.join(" "));
    }
    let preview = paragraphs
        .into_iter()
        .take(2)
        .collect::<Vec<_>>()
        .join("\n\n");
    preview.chars().take(NOTE_PREVIEW_CHARS).collect()
}

pub(crate) fn note_title(text: &str) -> String {
    let lines = || text.split('\n').map(|line| line.trim_end_matches('\r'));
    if let Some(title) = lines()
        .filter_map(heading)
        .next()
        .map(plain_title)
        .filter(|title| !title.is_empty())
    {
        return title;
    }
    let mut fenced = false;
    for line in lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let line = line.trim();
        if fenced || line.is_empty() || line == "---" {
            continue;
        }
        let title = plain_title(line);
        if !title.is_empty() {
            return title;
        }
    }
    "Untitled".to_owned()
}

fn heading(line: &str) -> Option<&str> {
    let indent = line.len() - line.trim_start().len();
    let rest = line.trim_start();
    if line[..indent].chars().count() > 3 {
        return None;
    }
    let hashes = rest.len() - rest.trim_start_matches('#').len();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &rest[hashes..];
    let text = after.trim_start();
    (text.len() < after.len() && !text.is_empty()).then_some(text)
}

fn plain_title(value: &str) -> String {
    let unlinked = links(&links(value, true), false);
    let plain: String = unlinked
        .chars()
        .filter(|c| !matches!(c, '*' | '_' | '`'))
        .collect();
    plain.trim().chars().take(NOTE_TITLE_CHARS).collect()
}

fn links(value: &str, images: bool) -> String {
    let opener = if images { "![" } else { "[" };
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find(opener) {
        out.push_str(&rest[..at]);
        let after = &rest[at + opener.len()..];
        let parsed = after.find(']').and_then(|close| {
            let label = &after[..close];
            let target = after[close + 1..].strip_prefix('(')?;
            let end = target.find(')')?;
            let used = close + 1 + 1 + end + 1;
            (images || !label.is_empty()).then_some((label, used))
        });
        match parsed {
            Some((label, used)) => {
                if !images {
                    out.push_str(label);
                }
                rest = &after[used..];
            }
            None => {
                out.push_str(opener);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn from_backend(error: BackendError) -> AgentFailure {
    let code = if error.uncertain {
        AgentErrorCode::Uncertain
    } else {
        match error.code {
            ErrorCode::Forbidden if error.reason.as_deref() == Some(NO_AGENT_TURN) => {
                AgentErrorCode::Unauthorized
            }
            ErrorCode::BadRequest => AgentErrorCode::InvalidInput,
            ErrorCode::NotFound => AgentErrorCode::NotFound,
            ErrorCode::Unsupported => AgentErrorCode::Unsupported,
            ErrorCode::Busy => AgentErrorCode::Busy,
            ErrorCode::Forbidden => AgentErrorCode::Forbidden,
            ErrorCode::Conflict if error.reason.is_none() => AgentErrorCode::RequestConflict,
            ErrorCode::LimitExceeded => AgentErrorCode::Limit,
            _ => AgentErrorCode::Blocked,
        }
    };
    let mut data = Map::new();
    if let Some(reason) = &error.reason {
        data.insert("reason".to_owned(), Value::String(reason.clone()));
    } else if code == AgentErrorCode::Blocked {
        data.insert(
            "reason".to_owned(),
            Value::String(error.code.as_str().to_owned()),
        );
    }
    if let Some(limit) = &error.limit {
        data.insert("limit".to_owned(), json!(limit));
    }
    let failure = AgentFailure::new(code, error.message);
    if data.is_empty() {
        failure
    } else {
        failure.with_data(Value::Object(data))
    }
}
