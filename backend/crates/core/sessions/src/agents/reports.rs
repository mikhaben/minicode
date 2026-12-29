use std::collections::HashMap;

use minicode_protocol::sessions::{AgentMessage, Block, TurnState};
use minicode_transcript::agent_app::{
    AgentTextSize, BatchPart, agent_batch_notice, agent_batch_text, agent_turn_text, is_batch_text,
};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

use crate::{errors::SessionError, store::SessionStore};

pub fn self_stop(message: &AgentMessage) -> bool {
    use minicode_protocol::sessions::{ActorKind, AgentMessageKind, AgentMessageStatus};
    message.kind == AgentMessageKind::Outcome
        && message.status == Some(AgentMessageStatus::Stopped)
        && message.stopped_by.as_ref().is_some_and(|actor| {
            actor.kind == ActorKind::Agent && actor.session_id.as_ref() == Some(&message.to)
        })
}

pub fn routine(message: &AgentMessage) -> bool {
    use minicode_protocol::sessions::{AgentMessageKind, AgentMessageStatus};
    message.kind == AgentMessageKind::Outcome
        && message.status == Some(AgentMessageStatus::Settled)
        && message.quota.is_none()
        && message.coordination.is_none()
        && message.automation.is_none()
}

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
    (used + size.batch_chars()) as u64 > crate::command::PROMPT_CHARS
}

pub fn delivery_text(messages: &[AgentMessage]) -> String {
    let rendered = agent_turn_text(messages);
    let chars = rendered.chars().count();
    if chars as u64 <= crate::command::PROMPT_CHARS {
        return rendered;
    }
    if messages.iter().any(|m| m.queue_after_turn)
        && let Some(short) = fit_reports(messages, None, crate::command::PROMPT_CHARS as usize)
        && short.chars().count() as u64 <= crate::command::PROMPT_CHARS
    {
        return short;
    }
    match stored_report_text(messages, chars) {
        Some(stored) if messages.len() > 1 => agent_batch_notice(messages, BatchPart::End, &stored),
        Some(stored) => stored,
        None => rendered,
    }
}

pub(crate) fn batch_part_text(
    messages: &[AgentMessage],
    text: &str,
    part: Option<BatchPart>,
    used: usize,
) -> String {
    let Some(part) = part else {
        return if messages.len() > 1 || is_batch_text(text) {
            delivery_text(messages)
        } else {
            text.to_owned()
        };
    };
    let batch = agent_batch_text(messages, part);
    if (used + batch.chars().count()) as u64 <= crate::command::PROMPT_CHARS {
        return batch;
    }
    let chars = agent_turn_text(messages).chars().count();
    match stored_report_text(messages, chars) {
        Some(stored) => agent_batch_notice(messages, part, &stored),
        None => batch,
    }
}

fn excerpt(message: &AgentMessage, keep: usize, page: &AgentMessage) -> String {
    let head = message
        .body
        .chars()
        .take(keep.div_ceil(2))
        .collect::<String>();
    let tail = message
        .body
        .chars()
        .rev()
        .take(keep / 2)
        .collect::<Vec<_>>();
    let tail = tail.into_iter().rev().collect::<String>();
    let command = stored_report_text(std::slice::from_ref(page), message.body.chars().count())
        .unwrap_or_default();
    format!("{head}\n…\n{command}\n…\n{tail}")
}

pub fn compact_capacity(size: &mut AgentTextSize, messages: &[AgentMessage]) {
    for message in messages {
        if routine(message) && message.delivery_id.is_some() {
            let mut short = message.clone();
            short.body = excerpt(message, 2, message);
            short.truncated = true;
            if short.body.chars().count() < message.body.chars().count() {
                add_report_capacity(size, &[short]);
                continue;
            }
        }
        add_report_capacity(size, std::slice::from_ref(message));
    }
}

pub(crate) fn fit_reports(
    messages: &[AgentMessage],
    part: Option<BatchPart>,
    target: usize,
) -> Option<String> {
    let render = |entries: &[AgentMessage]| match part {
        Some(part) => agent_batch_text(entries, part),
        None => agent_turn_text(entries),
    };
    let mut total = render(messages).chars().count();
    if total <= target {
        return None;
    }
    let task = messages
        .last()
        .filter(|m| m.queue_after_turn && m.delivery_id.is_some());
    let mut ranked: Vec<_> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| routine(m) && (m.delivery_id.is_some() || task.is_some()))
        .map(|(index, m)| (index, m.body.chars().count()))
        .collect();
    ranked.sort_by_key(|(_, len)| std::cmp::Reverse(*len));
    let measure = |m: &AgentMessage| {
        let mut size = AgentTextSize::default();
        size.push(m);
        if part.is_some()
            || (messages.len() > 1 && messages.iter().all(|m| m.delivery_id.is_some()))
        {
            size.batch_chars()
        } else {
            size.single_chars().unwrap_or_default()
        }
    };
    let mut shown = messages.to_vec();
    for (index, len) in ranked {
        if total <= target {
            break;
        }
        let original = &messages[index];
        let page = task.unwrap_or(original);
        let old = measure(original);
        let short = &mut shown[index];
        short.truncated = true;
        short.body = excerpt(original, 2, page);
        let min = measure(short);
        if min >= old {
            short.clone_from(original);
            continue;
        }
        let desired = old.saturating_sub(total - target);
        if min < desired {
            let mut low = 2;
            let mut high = len;
            while low + 1 < high {
                let mid = low + (high - low) / 2;
                short.body = excerpt(original, mid, page);
                if measure(short) <= desired {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            short.body = excerpt(original, low, page);
        }
        total = total + measure(short) - old;
    }
    Some(render(&shown))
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

    fn batched(chars: usize) -> AgentMessage {
        let mut size = AgentTextSize::default();
        size.push(&sized(1_000));
        sized(chars - (size.batch_chars() - 1_000))
    }

    #[test]
    fn a_packet_is_measured_with_its_batch_element_at_the_limit() {
        let limit = PROMPT_CHARS as usize;
        for (chars, exceeds) in [(limit, false), (limit + 1, true)] {
            let mut size = AgentTextSize::default();
            add_report_capacity(&mut size, &[batched(chars)]);
            assert_eq!(size.batch_chars(), chars);
            assert_eq!(exceeds_packet(&size, 0), exceeds, "{chars}");
            assert_eq!(exceeds_packet(&size, 1), size.batch_chars() + 1 > limit);
        }
        let whole = [batched(limit)];
        for part in [BatchPart::More, BatchPart::Later, BatchPart::End] {
            let text = batch_part_text(&whole, &delivery_text(&whole), Some(part), 0);
            assert_eq!(text, agent_batch_text(&whole, part));
            assert!(text.chars().count() <= limit);
        }
    }

    #[test]
    fn a_lone_report_too_large_for_a_batch_element_is_read_in_pages() {
        let lone = [sized(PROMPT_CHARS as usize)];
        let whole = delivery_text(&lone);
        assert_eq!(whole, agent_turn_text(&lone));
        assert_eq!(batch_part_text(&lone, &whole, None, 0), whole);
        let text = batch_part_text(&lone, &whole, Some(BatchPart::More), 0);
        assert!(text.starts_with("<minicode kind=\"batch\" updates=\"1\""));
        assert!(text.contains("stored the complete 256000-character report"));
        assert!(
            text.contains("sessions read --sessionId 'parent' --deliveryId 'delivery' --offset 0")
        );
        assert!(text.ends_with("do not poll.\n</minicode>"));
    }

    #[test]
    fn a_lone_report_returns_to_its_own_envelope_when_nothing_follows() {
        let report = [sized(400)];
        let whole = delivery_text(&report);
        let more = batch_part_text(&report, &whole, Some(BatchPart::More), 0);
        assert_ne!(more, whole);
        assert_eq!(batch_part_text(&report, &more, None, 0), whole);
        assert_eq!(
            batch_part_text(&report, "as it came", None, 0),
            "as it came"
        );
    }
}
