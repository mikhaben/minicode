use minicode_protocol::sessions::{Block, Session, TurnState, UserBlock};
use minicode_sessions::api::{fallback_continue_id, queued_turn_anchor};

pub(crate) fn latest_turn_anchor(session: &Session) -> Option<(String, TurnState)> {
    let start = session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) if user.turn.is_some() => Some(user.id.as_str()),
            _ => None,
        })?;
    Some(follow_turn_chain(session, start))
}

fn follow_turn_chain(session: &Session, start_anchor: &str) -> (String, TurnState) {
    let user_by_id = |id: &str| {
        session.blocks.iter().find_map(|block| match &**block {
            Block::User(user) if user.id == id => Some(user),
            _ => None,
        })
    };

    let mut current_id = start_anchor.to_owned();
    let mut hops = 0_usize;
    let max_hops = session.blocks.len().saturating_add(1);
    let mut last_terminal: Option<(String, TurnState)> = None;

    loop {
        match user_by_id(&current_id) {
            None => {
                let queued = session.queued_messages.iter().any(|queued| {
                    queued_turn_anchor(&session.id, &queued.id) == current_id
                        || queued.id == current_id
                });
                if queued {
                    return (current_id, TurnState::Running);
                }
                return last_terminal.unwrap_or((current_id, TurnState::Unknown));
            }
            Some(UserBlock { turn: None, .. }) => {
                if hops > 0 {
                    return (current_id, TurnState::Running);
                }
                return last_terminal.unwrap_or((current_id, TurnState::Unknown));
            }
            Some(UserBlock {
                id,
                turn: Some(turn),
                ..
            }) => match turn.state {
                TurnState::Running | TurnState::Submitted => {
                    return (id.clone(), TurnState::Running);
                }
                state => {
                    if let Some(fallback) = &turn.fallback
                        && hops < max_hops
                    {
                        let queue_id = fallback_continue_id(&session.id, &turn.run_id);
                        let queued_for_fallback = session.queued_messages.iter().any(|queued| {
                            queued.id == queue_id
                                || queued_turn_anchor(&session.id, &queued.id)
                                    == fallback.continued_as
                        });
                        last_terminal = Some((id.clone(), state));
                        if queued_for_fallback {
                            return (fallback.continued_as.clone(), TurnState::Running);
                        }
                        current_id = fallback.continued_as.clone();
                        hops += 1;
                        continue;
                    }
                    return (id.clone(), state);
                }
            },
        }
    }
}

pub(crate) fn target_reaches_anchor(
    session: &Session,
    target_turn: &str,
    current_anchor: &str,
) -> bool {
    if target_turn == current_anchor {
        return true;
    }
    let (end_anchor, _) = follow_turn_chain(session, target_turn);
    end_anchor == current_anchor
}

pub(crate) fn is_terminal_turn(state: TurnState) -> bool {
    matches!(
        state,
        TurnState::Settled | TurnState::Failed | TurnState::Stopped | TurnState::Interrupted
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use minicode_protocol::HarnessId;
    use minicode_protocol::sessions::{
        Block, FallbackReason, LatestTurn, QueuedMessage, Session, TurnFallback, TurnModel,
        TurnState, UserBlock,
    };
    use minicode_sessions::api::queued_turn_anchor;
    use serde_json::json;

    use super::{latest_turn_anchor, target_reaches_anchor};

    fn test_session(id: &str) -> Session {
        serde_json::from_value(json!({
            "id": id,
            "harness": "claude",
            "model": "claude-sonnet",
            "modelSettings": {},
            "runtimeMode": "fullAccess",
            "title": "Test",
            "cwd": "/tmp"
        }))
        .unwrap()
    }

    fn user_block(id: &str, turn: Option<LatestTurn>) -> Arc<Block> {
        Arc::new(Block::User(UserBlock {
            id: id.to_owned(),
            text: "hi".to_owned(),
            turn,
            ..UserBlock::default()
        }))
    }

    #[test]
    fn latest_turn_anchor_skips_steer_blocks_without_turn() {
        let mut session = test_session("s1");
        session.blocks.push(user_block(
            "turn-2",
            Some(LatestTurn {
                run_id: "r2".to_owned(),
                state: TurnState::Running,
                ..LatestTurn::default()
            }),
        ));
        session.blocks.push(user_block("steer-1", None));

        assert_eq!(
            latest_turn_anchor(&session),
            Some(("turn-2".to_owned(), TurnState::Running))
        );
    }

    #[test]
    fn latest_turn_anchor_follows_queued_fallback_as_running() {
        let mut session = test_session("s1");
        let continued = queued_turn_anchor("s1", "q-fb");
        session.blocks.push(user_block(
            "turn-1",
            Some(LatestTurn {
                run_id: "r1".to_owned(),
                state: TurnState::Failed,
                fallback: Some(TurnFallback {
                    reason: FallbackReason::Overloaded,
                    from: TurnModel {
                        harness: HarnessId::new("claude"),
                        id: "m1".to_owned(),
                        name: "M1".to_owned(),
                    },
                    to: TurnModel {
                        harness: HarnessId::new("claude"),
                        id: "m2".to_owned(),
                        name: "M2".to_owned(),
                    },
                    continued_as: continued.clone(),
                }),
                ..LatestTurn::default()
            }),
        ));
        session.queued_messages.push(QueuedMessage {
            id: "q-fb".to_owned(),
            text: "continue".to_owned(),
            ..QueuedMessage::default()
        });

        assert_eq!(
            latest_turn_anchor(&session),
            Some((continued.clone(), TurnState::Running))
        );
        assert!(target_reaches_anchor(&session, "turn-1", &continued));
        assert!(!target_reaches_anchor(&session, "other-turn", &continued));
    }
}
