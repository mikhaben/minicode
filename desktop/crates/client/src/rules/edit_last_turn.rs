use std::sync::Arc;

use minicode_protocol::sessions::{Block, Session, UserBlock};

use super::session_turns::is_compaction_turn;

pub fn harness_supports_edit_last_turn(harness: &str) -> bool {
    matches!(harness, "pi" | "codex" | "opencode")
}

pub fn last_user_turn_block(blocks: &[Arc<Block>]) -> Option<&UserBlock> {
    blocks.iter().rev().find_map(|block| match block.as_ref() {
        Block::User(user) if !user.draft => Some(user),
        _ => None,
    })
}

pub fn can_edit_last_turn(session: &Session) -> bool {
    if session.inbox_ask.is_some()
        || session.busy
        || session.pending_question.is_some()
        || session.handoff.is_some()
    {
        return false;
    }
    if session.editing_queued_message_id.is_some() || !session.queued_messages.is_empty() {
        return false;
    }
    let harness = session.harness.as_str();
    if !harness_supports_edit_last_turn(harness) {
        return false;
    }
    let Some(block) = last_user_turn_block(&session.blocks) else {
        return false;
    };
    if harness == "codex" && block.provider_turn_id.is_none() {
        return false;
    }
    block.note_card.is_none() && block.wake.is_none() && !is_compaction_turn(block)
}
