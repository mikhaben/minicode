use std::collections::HashMap;

use minicode_protocol::sessions::{AgentMessage, Block, TurnState};
use minicode_transcript::agent_app::{AgentTextSize, agent_turn_text};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

use crate::{errors::SessionError, store::SessionStore};

pub fn followup_queue_id(delivery: &str) -> String {
    hex::encode(Sha256::digest(delivery.as_bytes()))
}

pub fn refresh_attempts(
    conn: &Connection,
    messages: &mut [AgentMessage],
) -> Result<(), SessionError> {
    let mut cache: HashMap<String, (bool, Option<(String, TurnState)>)> = HashMap::new();
    for message in messages {
        let Some(source) = message.attempt_id.as_ref() else {
            continue;
        };
        let (missing, latest_turn) = match cache.get(&message.from) {
            Some(cached) => cached,
            None => {
                let latest = SessionStore::latest_turn_row(conn, &message.from)?;
                let missing = latest.is_none() && SessionStore::app(conn, &message.from)?.is_none();
                let current = match latest {
                    Some((anchor, _)) => SessionStore::block(conn, &message.from, &anchor)?,
                    None => None,
                };
                let turn = match current {
                    Some(Block::User(user)) => user.turn.map(|turn| (turn.run_id, turn.state)),
                    _ => None,
                };
                cache.entry(message.from.clone()).or_insert((missing, turn))
            }
        };
        if *missing {
            message.historical = true;
            if message.coordination == Some(minicode_protocol::sessions::Coordination::Finding) {
                message.policy = Some(minicode_protocol::sessions::DeliveryPolicy::Passive);
            }
        }
        let newer = latest_turn
            .as_ref()
            .filter(|(run_id, _)| run_id != source)
            .cloned();
        message.newer_attempt_state = newer.as_ref().map(|(_, state)| *state);
        message.newer_attempt_id = newer.map(|(run_id, _)| run_id);
    }
    Ok(())
}

pub fn add_report_capacity(size: &mut AgentTextSize, messages: &[AgentMessage]) {
    for original in messages {
        let mut message = original.clone();
        if message.attempt_id.is_some() {
            if message.newer_attempt_id.as_ref().is_none_or(|id| {
                minicode_harness::shared::envelope::envelope_attribute(id)
                    .chars()
                    .count()
                    < uuid::fmt::Hyphenated::LENGTH
            }) {
                message.newer_attempt_id = Some(uuid::Uuid::nil().to_string());
            }
            message.newer_attempt_state = Some(TurnState::Interrupted);
            message.historical = true;
            if message.coordination == Some(minicode_protocol::sessions::Coordination::Finding) {
                message.policy = Some(minicode_protocol::sessions::DeliveryPolicy::Passive);
            }
        }
        size.push(&message);
    }
}

pub fn delivery_text(messages: &[AgentMessage]) -> String {
    let rendered = agent_turn_text(messages);
    let chars = rendered.chars().count();
    if chars as u64 <= crate::command::PROMPT_CHARS {
        return rendered;
    }
    let Some(first) = messages.iter().find(|m| m.delivery_id.is_some()) else {
        return rendered;
    };
    format!(
        "Minicode stored the complete {chars}-character report in this turn. Read it in pages with\nminicode-cli sessions read --sessionId {} --deliveryId {} --offset 0",
        minicode_platform::service::shell_quote(&first.to),
        minicode_platform::service::shell_quote(first.delivery_id.as_deref().unwrap_or_default())
    )
}
