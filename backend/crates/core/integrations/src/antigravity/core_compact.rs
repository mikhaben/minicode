use serde_json::Value;

use super::{Core, Prompt};
use crate::antigravity::{acp, quota};
use minicode_harness::api::{HarnessEvent, TurnOutcome};
use minicode_protocol::sessions::FallbackReason;

const OUT_OF_QUOTA: &str =
    "Antigravity reached its usage limit, so the conversation was not compacted.";
const NO_CAPACITY: &str =
    "Antigravity's model is out of server capacity, so the conversation was not compacted.";

impl Core {
    pub(in crate::antigravity) fn begin_compact(&mut self) -> u64 {
        let seq = self.begin();
        if let Some(turn) = self.turn.as_mut() {
            turn.compaction_reply = Some(String::new());
        }
        seq
    }

    pub(in crate::antigravity) fn compact_sent(&mut self, rpc: u64) {
        if let Some(turn) = self.turn.as_mut() {
            turn.prompts.push(Prompt { rpc, run_id: None });
        }
        self.ack();
    }

    pub(in crate::antigravity) fn take_compacted(&mut self) -> bool {
        std::mem::take(&mut self.compacted)
    }

    pub(super) fn compacting(&self) -> bool {
        self.turn
            .as_ref()
            .is_some_and(|turn| turn.compaction_reply.is_some())
    }

    pub(super) fn compaction_takes(&mut self, kind: &str, update: &Value) -> bool {
        let Some(reply) = self
            .turn
            .as_mut()
            .and_then(|turn| turn.compaction_reply.as_mut())
        else {
            return false;
        };
        match kind {
            "usage_update" | "agent_thought_chunk" => true,
            "agent_message_chunk" => match acp::chunk_text(update) {
                Some(text) if !quota::is_notice(text) && quota::terminal_error(text).is_none() => {
                    reply.push_str(text);
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    pub(super) fn compaction_outcome(&mut self, outcome: TurnOutcome) -> TurnOutcome {
        let Some(turn) = self.turn.as_ref() else {
            return outcome;
        };
        let Some(reply) = turn.compaction_reply.as_deref().map(str::trim) else {
            return outcome;
        };
        if outcome != TurnOutcome::Completed {
            return outcome;
        }
        let (message, unavailable) = if turn.limit.is_some() {
            (OUT_OF_QUOTA.to_owned(), Some(FallbackReason::UsageLimit))
        } else if turn.out_of_capacity {
            (NO_CAPACITY.to_owned(), Some(FallbackReason::Overloaded))
        } else if !reply.is_empty() {
            (
                format!("Antigravity answered instead of compacting the conversation: {reply}"),
                None,
            )
        } else {
            self.compacted = true;
            self.event(HarnessEvent::ContextUnknown);
            return TurnOutcome::Completed;
        };
        TurnOutcome::Failed {
            message,
            auth_required: false,
            unavailable,
        }
    }
}
