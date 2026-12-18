use minicode_protocol::sessions::{AssistantBlock, Block, UserBlock};

pub fn user(id: &str, text: &str) -> Block {
    Block::User(UserBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        attachments: Vec::new(),
        started_at: None,
        duration_ms: None,
        turn_model: None,
        provider_turn_id: None,
        turn_metrics: None,
        ..UserBlock::default()
    })
}

pub fn assistant(id: &str, text: &str) -> Block {
    Block::Assistant(AssistantBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        streaming: false,
    })
}
