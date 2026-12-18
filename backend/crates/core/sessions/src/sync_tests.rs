use std::sync::Arc;

use minicode_protocol::sessions::{
    AssistantBlock, Block, HostSession, PreviewKind, ReasoningBlock, SessionAppend, SessionSync,
    ToolBlock, ToolPreview,
};

use crate::core::fixtures::value;
use crate::sync::{AppendState, ChatState, Outgoing, StoredBlock, StoredSnapshot};

fn stored_block(block: &Block) -> StoredBlock {
    StoredBlock {
        id: block.id().to_owned(),
        json: serde_json::to_string(block).unwrap().into(),
    }
}

fn historical_blocks(count: usize, payload_bytes: usize) -> Vec<Block> {
    let payload = "a".repeat(payload_bytes);
    let mut blocks = Vec::with_capacity(count * 2);
    for index in 0..count {
        blocks.push(Block::Reasoning(ReasoningBlock {
            id: format!("r-{index}"),
            text: format!("thought-{index}:{payload}"),
            streaming: false,
        }));
        blocks.push(Block::Assistant(AssistantBlock {
            id: format!("a-{index}"),
            text: format!("reply-{index}:{payload}"),
            streaming: false,
        }));
    }
    blocks
}

fn delta_sync(revision: u64, blocks: Vec<Arc<Block>>) -> Outgoing {
    let mut session = value("s1", Vec::new());
    session.revision = revision;
    session.updated_at = 100 + revision as i64;
    Outgoing::Sync(SessionSync::Delta {
        base: revision - 1,
        value: session,
        block_ids: None,
        blocks,
        appends: Vec::new(),
    })
}

#[test]
fn append_state_retains_only_streaming_text_blocks() {
    let mut blocks = historical_blocks(100, 4096);
    blocks.push(Block::Assistant(AssistantBlock {
        id: "live".to_owned(),
        text: "hello 🙂".to_owned(),
        streaming: true,
    }));
    let stored: Vec<StoredBlock> = blocks.iter().map(stored_block).collect();
    let mut snapshot = Outgoing::Stored(StoredSnapshot {
        value: value("s1", Vec::new()),
        window: None,
        blocks: stored,
    });
    let mut state = AppendState::default();
    state.apply(&mut snapshot).unwrap();
    assert_eq!(
        state.retained_entries(),
        1,
        "snapshot retained {} entries ({} bytes)",
        state.retained_entries(),
        state.retained_payload_bytes()
    );
    let mut growing = delta_sync(
        2,
        vec![Arc::new(Block::Assistant(AssistantBlock {
            id: "live".to_owned(),
            text: "hello 🙂!".to_owned(),
            streaming: true,
        }))],
    );
    state.apply(&mut growing).unwrap();
    let Outgoing::Sync(SessionSync::Delta {
        blocks: delta_blocks,
        appends,
        ..
    }) = &growing
    else {
        panic!("expected delta");
    };
    assert!(delta_blocks.is_empty());
    assert_eq!(
        appends,
        &vec![SessionAppend {
            block_id: "live".to_owned(),
            from: 8,
            append: "!".to_owned(),
        }]
    );
    assert_eq!(state.retained_entries(), 1);
    let mut finished = delta_sync(
        3,
        vec![Arc::new(Block::Assistant(AssistantBlock {
            id: "live".to_owned(),
            text: "hello 🙂!".to_owned(),
            streaming: false,
        }))],
    );
    state.apply(&mut finished).unwrap();
    let Outgoing::Sync(SessionSync::Delta {
        blocks: finished_blocks,
        appends: finished_appends,
        ..
    }) = &finished
    else {
        panic!("expected delta");
    };
    assert_eq!(finished_blocks.len(), 1);
    assert!(finished_appends.is_empty());
    assert_eq!(
        state.retained_entries(),
        0,
        "after stream close retained {} entries ({} bytes)",
        state.retained_entries(),
        state.retained_payload_bytes()
    );
    assert_eq!(state.retained_payload_bytes(), 0);
}

#[test]
fn chat_state_deduplicates_without_retaining_full_block_bodies() {
    let mut blocks = historical_blocks(100, 4096);
    blocks.push(Block::Tool(ToolBlock {
        id: "t1".to_owned(),
        call_id: None,
        title: "Read".to_owned(),
        kind: Some("read".to_owned()),
        status: Some("running".to_owned()),
        detail: None,
        preview: Some(ToolPreview::new(PreviewKind::Shell)),
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    }));
    let stored: Vec<StoredBlock> = blocks.iter().map(stored_block).collect();
    let raw_bytes: usize = stored.iter().map(|block| block.json.len()).sum();
    let mut snapshot = Outgoing::Stored(StoredSnapshot {
        value: HostSession {
            revision: 1,
            ..value("s1", Vec::new())
        },
        window: None,
        blocks: stored,
    });
    let mut state = ChatState::default();
    assert!(state.apply(&mut snapshot));
    assert_eq!(state.retained_entries(), blocks.len());
    let retained = state.retained_payload_bytes();
    assert!(
        retained <= blocks.len() * 32,
        "chat state retained {retained} bytes for {} blocks ({raw_bytes} raw bytes)",
        blocks.len()
    );
    let mut unchanged = delta_sync(
        2,
        vec![Arc::new(Block::Tool(ToolBlock {
            id: "t1".to_owned(),
            call_id: None,
            title: "Read".to_owned(),
            kind: Some("read".to_owned()),
            status: Some("running".to_owned()),
            detail: None,
            preview: Some(ToolPreview::new(PreviewKind::Shell)),
            background: false,
            streaming: false,
            approval: None,
            agent_run: None,
        }))],
    );
    assert!(!state.apply(&mut unchanged));
    let mut changed = delta_sync(
        3,
        vec![Arc::new(Block::Tool(ToolBlock {
            id: "t1".to_owned(),
            call_id: None,
            title: "Read".to_owned(),
            kind: Some("read".to_owned()),
            status: Some("completed".to_owned()),
            detail: None,
            preview: Some(ToolPreview::new(PreviewKind::Shell)),
            background: false,
            streaming: false,
            approval: None,
            agent_run: None,
        }))],
    );
    assert!(state.apply(&mut changed));
}
