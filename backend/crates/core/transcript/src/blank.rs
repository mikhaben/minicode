use minicode_protocol::sessions::{Block, Session};

pub fn is_blank_session(session: &Session) -> bool {
    !session.busy
        && !session
            .blocks
            .iter()
            .any(|block| matches!(**block, Block::User(_)))
}

#[cfg(test)]
mod tests {
    use minicode_integrations::claude;
    use std::sync::Arc;

    use super::*;
    use minicode_protocol::sessions::{SystemBlock, UserBlock};

    fn empty() -> Session {
        crate::session::test_session(claude::ID, "/repo", Vec::new())
    }

    #[test]
    fn blank_until_a_turn_starts() {
        let mut session = empty();
        session.blocks.push(Arc::new(Block::System(SystemBlock {
            id: "note".into(),
            text: "Compacting".into(),
            notice: None,
            interjection: None,
            auth_required: false,
            start_timed_out: false,
            question_answer: None,
        })));
        assert!(is_blank_session(&session));

        let mut busy = session.clone();
        busy.busy = true;
        assert!(!is_blank_session(&busy));

        session.blocks.push(Arc::new(Block::User(UserBlock {
            id: "u".into(),
            text: "hi".into(),
            attachments: Vec::new(),
            started_at: None,
            duration_ms: None,
            turn_model: None,
            provider_turn_id: None,
            turn_metrics: None,
            ..UserBlock::default()
        })));
        assert!(!is_blank_session(&session));
    }
}
