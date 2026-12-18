use std::sync::Arc;

use minicode_app_client::rules::requests::running_turn_start;
use minicode_protocol::sessions::{Block, TurnState, UserBlock};
use serde_json::json;

fn blocks(kinds: &[&str]) -> Vec<Arc<Block>> {
    kinds
        .iter()
        .enumerate()
        .map(|(index, kind)| {
            let value = match *kind {
                "reply" => json!({"id": format!("b{index}"), "role": "assistant", "text": "Reply"}),
                "plain" => json!({"id": format!("b{index}"), "role": "user", "text": "Steer"}),
                "draft" => {
                    json!({"id": format!("b{index}"), "role": "user", "text": "Draft", "draft": true})
                }
                state => json!({"id": format!("b{index}"), "role": "user", "text": "Ask",
                    "turn": {"runId": format!("r{index}"), "state": state}}),
            };
            Arc::new(serde_json::from_value(value).expect("a synthetic block"))
        })
        .collect()
}

fn opened_reading_forwards(blocks: &[Arc<Block>], busy: bool) -> Option<usize> {
    let user = |index: usize| -> &UserBlock {
        let Block::User(user) = blocks[index].as_ref() else {
            panic!("an opener is a user block");
        };
        user
    };
    let mut start: Option<usize> = None;
    for (index, block) in blocks.iter().enumerate() {
        if !matches!(block.as_ref(), Block::User(_)) {
            continue;
        }
        let steers = user(index).turn.is_none()
            && !user(index).draft
            && start.is_some_and(|at| user(at).turn.is_some());
        if !steers {
            start = Some(index);
        }
    }
    let running = start
        .and_then(|at| user(at).turn.as_ref())
        .map_or(busy, |turn| {
            matches!(turn.state, TurnState::Submitted | TurnState::Running)
        });
    running.then(|| start.unwrap_or(0))
}

#[test]
fn the_open_turn_read_from_the_end_is_the_one_a_read_from_the_start_finds() {
    const KINDS: [&str; 5] = ["reply", "plain", "draft", "running", "settled"];
    const LENGTH: u32 = 5;
    for case in 0..KINDS.len().pow(LENGTH) {
        let kinds: Vec<_> = (0..LENGTH)
            .map(|at| KINDS[case / KINDS.len().pow(at) % KINDS.len()])
            .collect();
        let blocks = blocks(&kinds);
        for busy in [false, true] {
            assert_eq!(
                running_turn_start(&blocks, busy),
                opened_reading_forwards(&blocks, busy),
                "{kinds:?}, busy {busy}"
            );
        }
    }
}
