use std::collections::HashMap;

use minicode_protocol::sessions::{AgentMessage, Block, TurnState};
use minicode_transcript::agent_app::{AgentTextSize, BatchPart, agent_turn_text};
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

pub fn exceeds_packet(size: &AgentTextSize, used: usize) -> bool {
    (used + size.chars() + BatchPart::MAX_CHARS) as u64 > crate::command::PROMPT_CHARS
}

pub fn delivery_text(messages: &[AgentMessage]) -> String {
    let rendered = agent_turn_text(messages);
    let chars = rendered.chars().count();
    if chars as u64 <= crate::command::PROMPT_CHARS {
        return rendered;
    }
    stored_report_text(messages, chars).unwrap_or(rendered)
}

pub(crate) fn batch_part_text(
    messages: &[AgentMessage],
    text: &str,
    part: Option<BatchPart>,
) -> String {
    let text = BatchPart::strip(text);
    let Some(part) = part else {
        return text.to_owned();
    };
    let closed = part.close(text);
    if closed.chars().count() as u64 <= crate::command::PROMPT_CHARS {
        return closed;
    }
    stored_report_text(messages, text.chars().count()).map_or(closed, |stored| part.close(&stored))
}

fn stored_report_text(messages: &[AgentMessage], chars: usize) -> Option<String> {
    let first = messages.iter().find(|m| m.delivery_id.is_some())?;
    Some(format!(
        "Minicode stored the complete {chars}-character report in this turn. Read it in pages with\nminicode-cli sessions read --sessionId {} --deliveryId {} --offset 0",
        minicode_platform::service::shell_quote(&first.to),
        minicode_platform::service::shell_quote(first.delivery_id.as_deref().unwrap_or_default())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::PROMPT_CHARS;
    use minicode_protocol::sessions::AgentMessageKind;

    fn sized(chars: usize) -> AgentMessage {
        let mut message = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Outcome,
            from: "child".into(),
            to: "parent".into(),
            delivery_id: Some("delivery".into()),
            body: "x".into(),
            ..AgentMessage::default()
        };
        let framing = agent_turn_text(std::slice::from_ref(&message))
            .chars()
            .count()
            - 1;
        message.body = "x".repeat(chars - framing);
        message
    }

    #[test]
    fn a_packet_keeps_room_for_its_batch_notice_at_the_limit() {
        let fits = PROMPT_CHARS as usize - BatchPart::MAX_CHARS;
        for (chars, exceeds) in [(fits, false), (fits + 1, true)] {
            let mut size = AgentTextSize::default();
            add_report_capacity(&mut size, &[sized(chars)]);
            assert_eq!(exceeds_packet(&size, 0), exceeds, "{chars}");
        }
        for part in [BatchPart::More, BatchPart::Later, BatchPart::End] {
            let whole = [sized(fits)];
            let text = batch_part_text(&whole, &delivery_text(&whole), Some(part));
            assert_eq!(text, part.close(&agent_turn_text(&whole)));
            assert!(part.close("").len() <= BatchPart::MAX_CHARS);
            assert!(text.chars().count() as u64 <= PROMPT_CHARS);
        }
    }

    #[test]
    fn a_lone_report_without_room_for_the_notice_is_read_in_pages() {
        let lone = [sized(PROMPT_CHARS as usize)];
        let whole = delivery_text(&lone);
        assert_eq!(whole, agent_turn_text(&lone));
        assert_eq!(batch_part_text(&lone, &whole, None), whole);
        let text = batch_part_text(&lone, &whole, Some(BatchPart::More));
        assert!(text.contains("sessions read --sessionId parent --deliveryId delivery --offset 0"));
        assert_eq!(BatchPart::More.close(BatchPart::strip(&text)), text);
    }

    #[test]
    fn a_batch_notice_is_replaced_and_never_repeated() {
        let report = [sized(400)];
        let whole = delivery_text(&report);
        let more = batch_part_text(&report, &whole, Some(BatchPart::More));
        let end = batch_part_text(&report, &more, Some(BatchPart::End));
        assert_eq!(end, BatchPart::End.close(&whole));
        assert_eq!(batch_part_text(&report, &end, None), whole);
    }
}
