use std::sync::Arc;

use minicode_protocol::sessions::{Block, Session, UserBlock};

use super::turns::{last_turn_block, reset_boundary};

#[derive(Debug, Clone, PartialEq)]
pub struct EditedResend {
    pub blocks: Vec<Arc<Block>>,
    pub provider_turn_id: Option<String>,
}

pub fn prepare_edited_resend(session: &Session, by_turn_id: bool) -> Option<EditedResend> {
    if !can_edit_last_turn(session, by_turn_id) {
        return None;
    }
    let last = last_user_turn(&session.blocks)?;
    let start = last_editable_turn_start(session, by_turn_id)?;
    Some(EditedResend {
        blocks: session.blocks[..start].to_vec(),
        provider_turn_id: last.provider_turn_id.clone(),
    })
}

fn can_edit_last_turn(session: &Session, by_turn_id: bool) -> bool {
    if session.busy
        || session.pending_question.is_some()
        || !session.queued_messages.is_empty()
        || session.handoff.is_some()
    {
        return false;
    }
    let Some(block) = last_user_turn(&session.blocks) else {
        return false;
    };
    if reset_boundary(&session.blocks) > last_turn_block(&session.blocks) {
        return false;
    }
    if by_turn_id && block.provider_turn_id.is_none() {
        return false;
    }
    block.note_card.is_none() && block.ci_context.is_none()
}

fn last_user_turn(blocks: &[Arc<Block>]) -> Option<&UserBlock> {
    user_turn(&blocks[last_turn_block(blocks)?])
}

fn user_turn(block: &Block) -> Option<&UserBlock> {
    match block {
        Block::User(user) if !user.draft => Some(user),
        _ => None,
    }
}

fn last_editable_turn_start(session: &Session, by_turn_id: bool) -> Option<usize> {
    let latest = last_turn_block(&session.blocks)?;
    let turn = user_turn(&session.blocks[latest])?
        .provider_turn_id
        .as_ref();
    let (true, Some(turn)) = (by_turn_id, turn) else {
        return Some(latest);
    };
    let mut start = latest;
    let floor = reset_boundary(&session.blocks).map_or(0, |at| at + 1);
    for index in (floor..latest).rev() {
        let Block::User(user) = &*session.blocks[index] else {
            continue;
        };
        if user.provider_turn_id.as_ref() != Some(turn) {
            break;
        }
        if !user.draft {
            start = index;
        }
    }
    Some(start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_integrations::{codex, opencode, pi};
    use minicode_protocol::HarnessId;
    use minicode_protocol::sessions::{
        AssistantBlock, NoteCard, PendingQuestion, QueuedMessage, RequestId,
    };

    fn user(id: &str, text: &str) -> UserBlock {
        UserBlock {
            id: id.into(),
            text: text.into(),
            started_at: Some(1),
            ..UserBlock::default()
        }
    }

    fn steer(id: &str, text: &str) -> UserBlock {
        UserBlock {
            id: id.into(),
            text: text.into(),
            dispatched_at: Some(2),
            accepted_at: Some(2),
            ..UserBlock::default()
        }
    }

    fn assistant(id: &str) -> Block {
        Block::Assistant(AssistantBlock {
            id: id.into(),
            text: "reply".into(),
            streaming: false,
        })
    }

    fn chat(harness: HarnessId, blocks: Vec<Block>) -> Session {
        Session {
            id: "s1".into(),
            model: "test".into(),
            title: "pi".into(),
            ..crate::session::test_session(harness, "/tmp", blocks)
        }
    }

    fn ids(edit: &EditedResend) -> Vec<&str> {
        edit.blocks.iter().map(|block| block.id()).collect()
    }

    #[test]
    fn blocks_editing_a_turn_that_carries_ci_context() {
        let repair = UserBlock {
            ci_context: Some("Run tests: expected 200, received 500".into()),
            ..user("repair", "Fix 1 failed CI check")
        };
        let session = chat(pi::ID, vec![Block::User(repair), assistant("reply")]);
        assert_eq!(prepare_edited_resend(&session, false), None);
    }

    fn reset_notice() -> Block {
        Block::System(minicode_protocol::sessions::SystemBlock {
            id: "reset".into(),
            text: "The conversation was reset.".into(),
            notice: Some(minicode_protocol::sessions::NoticeKind::Reset),
            interjection: None,
            auth_required: false,
            start_timed_out: false,
            question_answer: None,
        })
    }

    #[test]
    fn never_edits_across_a_reset() {
        let before = chat(
            pi::ID,
            vec![
                Block::User(user("u1", "first")),
                assistant("a1"),
                reset_notice(),
            ],
        );
        assert_eq!(prepare_edited_resend(&before, false), None);
        let after = chat(
            pi::ID,
            vec![
                Block::User(user("u1", "first")),
                reset_notice(),
                Block::User(user("u2", "second")),
                assistant("a2"),
            ],
        );
        let edit = prepare_edited_resend(&after, false).expect("editable");
        assert_eq!(ids(&edit), ["u1", "reset"]);
    }

    #[test]
    fn edits_the_latest_user_turn_and_ignores_drafts() {
        let draft = UserBlock {
            draft: true,
            ..user("draft", "saved draft")
        };
        let session = chat(
            pi::ID,
            vec![
                Block::User(user("u1", "first")),
                assistant("a1"),
                Block::User(user("u2", "second")),
                assistant("a2"),
                Block::User(draft),
            ],
        );
        let edit = prepare_edited_resend(&session, false).expect("editable");
        assert_eq!(ids(&edit), ["u1", "a1"]);
        assert_eq!(edit.provider_turn_id, None);
    }

    #[test]
    fn rewinds_the_whole_codex_turn_when_the_last_message_was_steered() {
        let turn = |block: UserBlock, provider: &str| {
            Block::User(UserBlock {
                provider_turn_id: Some(provider.into()),
                ..block
            })
        };
        let session = chat(
            codex::ID,
            vec![
                turn(user("u1", "text"), "t1"),
                assistant("a1"),
                turn(user("u2", "text"), "t2"),
                assistant("a2"),
                turn(steer("u3", "text"), "t2"),
                assistant("a3"),
            ],
        );
        let edit = prepare_edited_resend(&session, true).expect("editable");
        assert_eq!(ids(&edit), ["u1", "a1"]);
        assert_eq!(edit.provider_turn_id.as_deref(), Some("t2"));
        let unnamed = chat(
            codex::ID,
            vec![Block::User(user("u1", "x")), assistant("a1")],
        );
        assert_eq!(prepare_edited_resend(&unnamed, true), None);
    }

    #[test]
    fn cuts_a_steered_turn_at_its_prompt() {
        let carded = UserBlock {
            ci_context: Some("Run tests: expected 200, received 500".into()),
            ..steer(
                "s1",
                "Also add the word banana on its own line at the very end.",
            )
        };
        for steered in [
            steer(
                "s1",
                "Also add the word banana on its own line at the very end.",
            ),
            carded,
        ] {
            let session = chat(
                opencode::ID,
                vec![
                    Block::User(user("u0", "reply ok")),
                    assistant("a0"),
                    Block::User(user("u1", "Write the numbers from 1 to 80")),
                    assistant("a1"),
                    Block::User(steered),
                    assistant("a2"),
                ],
            );
            let edit = prepare_edited_resend(&session, false).expect("editable");
            assert_eq!(ids(&edit), ["u0", "a0"]);
        }
    }

    #[test]
    fn blocks_edit_while_busy_queued_or_carded() {
        let base = || {
            chat(
                opencode::ID,
                vec![Block::User(user("u1", "hello")), assistant("a1")],
            )
        };
        assert!(prepare_edited_resend(&base(), false).is_some());
        let mut busy = base();
        busy.busy = true;
        let mut queued = base();
        queued.queued_messages.push(QueuedMessage {
            id: "q1".into(),
            text: "next".into(),
            attachments: Vec::new(),
            note_card: None,
            ci_context: None,
            follow_up: None,
            ..QueuedMessage::default()
        });
        let mut asked = base();
        asked.pending_question = Some(PendingQuestion {
            request_id: RequestId("q".into()),
            title: None,
            questions: Vec::new(),
            auto_resolve_at: None,
        });
        let noted = chat(
            opencode::ID,
            vec![Block::User(UserBlock {
                note_card: Some(NoteCard {
                    id: "n".into(),
                    slug: "n".into(),
                    title: "N".into(),
                    source_cwd: None,
                }),
                ..user("u1", "hello")
            })],
        );
        for (name, session) in [
            ("busy", busy),
            ("queued", queued),
            ("asked", asked),
            ("noted", noted),
            ("empty", chat(pi::ID, Vec::new())),
        ] {
            assert_eq!(prepare_edited_resend(&session, false), None, "{name}");
        }
    }
}
