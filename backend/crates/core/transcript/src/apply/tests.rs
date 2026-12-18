use minicode_integrations::{claude, codex, opencode, pi};
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use crate::session::has_pending_approval;
mod agent_prompt;
mod prose;
mod tasks;
mod tools;
mod turns;
use minicode_harness::api::harness_event::QuestionDecision;
use minicode_harness::api::tool_preview::extract_tool_preview;
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{ContextUsage, PreviewKind, UserQuestion, UserQuestionOption};

fn new_session(harness: HarnessId, cwd: &str) -> Session {
    Session {
        id: "session".into(),
        title: String::new(),
        ..crate::session::test_session(harness, cwd, Vec::new())
    }
}

#[test]
fn unbound_approval_stays_in_its_turn_but_exact_ids_cross_turns() {
    let mut s = new_session(pi::ID, "/work");
    let opening = |id: &str| {
        let mut block = match user_block(id, id, Some(1)) {
            Block::User(block) => block,
            _ => unreachable!(),
        };
        block.turn = Some(Default::default());
        Arc::new(Block::User(block))
    };
    s.blocks.push(opening("turn-a"));
    apply(&mut s, started("old", "Bash", None, Some("completed")));
    s.blocks.push(opening("turn-b"));
    let window = s.blocks.len() - 1;
    apply(&mut s, approval("request", None, "Bash", None));
    assert!(tool(&s, "old").approval.is_none());
    assert!(has_pending_approval(&s.blocks[window..]));

    let mut s = new_session(pi::ID, "/work");
    s.blocks.push(opening("turn-a"));
    apply(&mut s, started("same", "Read", None, None));
    steer(&mut s, "follow up");
    apply(&mut s, approval("same-turn", None, "Read", None));
    assert!(tool(&s, "same").approval.is_some());
    s.blocks.push(opening("turn-b"));
    apply(&mut s, approval("exact", Some("same"), "Read", None));
    assert_eq!(
        tool(&s, "same").approval.as_ref().unwrap().request_id.0,
        "exact"
    );
}

fn user_block(id: &str, text: &str, started_at: Option<i64>) -> Block {
    Block::User(UserBlock {
        id: id.into(),
        text: text.into(),
        attachments: Vec::new(),
        started_at,
        duration_ms: None,
        turn_model: None,
        provider_turn_id: None,
        turn_metrics: None,
        ..UserBlock::default()
    })
}

fn send(session: &mut Session, text: &str, now: i64) {
    session.busy = true;
    let id = new_block_id();
    session
        .blocks
        .push(Arc::new(user_block(&id, text, Some(now))));
}

fn steer(session: &mut Session, text: &str) {
    let id = new_block_id();
    session.blocks.push(Arc::new(user_block(&id, text, None)));
}

fn apply(session: &mut Session, event: HarnessEvent) -> ChangedBlocks {
    apply_harness_event(session, &event)
}

fn delta(text: &str) -> HarnessEvent {
    HarnessEvent::MessageDelta { text: text.into() }
}

fn thinking(text: &str) -> HarnessEvent {
    HarnessEvent::ReasoningDelta { text: text.into() }
}

fn status(text: &str) -> HarnessEvent {
    HarnessEvent::Status { text: text.into() }
}

fn fatal(message: &str) -> HarnessEvent {
    HarnessEvent::Error {
        message: message.into(),
        continues: false,
        auth_required: false,
        unavailable: None,
    }
}

fn started(call_id: &str, title: &str, kind: Option<&str>, status: Option<&str>) -> HarnessEvent {
    HarnessEvent::ToolStarted {
        call_id: call_id.into(),
        title: title.into(),
        kind: kind.map(Into::into),
        status: status.map(Into::into),
        background: false,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }
}

fn updated(
    call_id: &str,
    title: Option<&str>,
    kind: Option<&str>,
    status: Option<&str>,
) -> HarnessEvent {
    HarnessEvent::ToolUpdated {
        call_id: call_id.into(),
        title: title.map(Into::into),
        kind: kind.map(Into::into),
        status: status.map(Into::into),
        detail: None,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }
}

fn approval(request: &str, call_id: Option<&str>, title: &str, kind: Option<&str>) -> HarnessEvent {
    HarnessEvent::ApprovalRequested {
        request_id: RequestId(request.into()),
        title: title.into(),
        kind: kind.map(Into::into),
        call_id: call_id.map(Into::into),
        preview: None,
    }
}

fn step(
    call_id: &str,
    step_id: &str,
    kind: AgentStepKind,
    text: &str,
    status: Option<&str>,
) -> HarnessEvent {
    HarnessEvent::AgentStep {
        call_id: call_id.into(),
        step_id: step_id.into(),
        kind,
        text: text.into(),
        tool_kind: None,
        status: status.map(Into::into),
        detail: None,
        preview: None,
        agent_name: None,
        agent_type: None,
    }
}

fn item(id: Option<&str>, text: &str, status: TaskStatus) -> TaskItem {
    TaskItem {
        id: id.map(Into::into),
        text: text.into(),
        status,
    }
}

fn tasks(key: Option<&str>, items: Vec<TaskItem>) -> HarnessEvent {
    HarnessEvent::TasksUpdated {
        key: key.map(Into::into),
        explanation: None,
        merge: false,
        authoritative: false,
        provider_session_id: None,
        items,
    }
}

fn text(block: &Block) -> &str {
    match block {
        Block::User(block) => &block.text,
        Block::Assistant(block) => &block.text,
        Block::Reasoning(block) => &block.text,
        Block::Tool(block) => &block.title,
        Block::Approval(block) => &block.text,
        Block::Tasks(block) => &block.text,
        Block::System(block) => &block.text,
        Block::Visual(block) => &block.title,
        Block::Image(_) | Block::Unknown(_) => "",
    }
}

fn texts(session: &Session) -> Vec<&str> {
    session.blocks.iter().map(|block| text(block)).collect()
}

fn role(block: &Block) -> &'static str {
    match block {
        Block::User(_) => "user",
        Block::Assistant(_) => "assistant",
        Block::Image(_) => "image",
        Block::Reasoning(_) => "reasoning",
        Block::Tool(_) => "tool",
        Block::Approval(_) => "approval",
        Block::Tasks(_) => "tasks",
        Block::System(_) => "system",
        Block::Visual(_) => "visual",
        Block::Unknown(_) => "unknown",
    }
}

fn roles(session: &Session) -> Vec<&'static str> {
    session.blocks.iter().map(|block| role(block)).collect()
}

fn streams(session: &Session) -> Vec<bool> {
    session
        .blocks
        .iter()
        .map(|block| is_streaming(block))
        .collect()
}

fn tool<'a>(session: &'a Session, call_id: &str) -> &'a ToolBlock {
    session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::Tool(tool) if tool.call_id.as_deref() == Some(call_id) => Some(tool),
            _ => None,
        })
        .expect("a tool row with that call id")
}

fn user_at(session: &Session, index: usize) -> &UserBlock {
    match &*session.blocks[index] {
        Block::User(user) => user,
        other => panic!("not a user block: {other:?}"),
    }
}

fn system_at(session: &Session, index: usize) -> &SystemBlock {
    match &*session.blocks[index] {
        Block::System(line) => line,
        other => panic!("not a system block: {other:?}"),
    }
}

fn task_lists(session: &Session) -> Vec<&TasksBlock> {
    session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::Tasks(list) => Some(list),
            _ => None,
        })
        .collect()
}

fn last(session: &Session) -> &Block {
    session.blocks.last().expect("a block")
}

fn assert_shared(before: &[Arc<Block>], after: &[Arc<Block>]) {
    assert_eq!(before.len(), after.len());
    for (index, (old, new)) in before.iter().zip(after).enumerate() {
        assert!(Arc::ptr_eq(old, new), "block {index} was copied");
    }
}

fn which_file() -> Vec<UserQuestion> {
    vec![UserQuestion {
        id: "Which file?".into(),
        header: None,
        prompt: "Which file?".into(),
        multi_select: false,
        allow_custom: true,
        options: ["a.ts", "b.ts"]
            .map(|name| UserQuestionOption {
                id: name.into(),
                label: name.into(),
                description: None,
            })
            .into(),
    }]
}

fn asked(title: Option<&str>) -> HarnessEvent {
    HarnessEvent::QuestionAsked {
        request_id: RequestId("3".into()),
        title: title.map(Into::into),
        questions: which_file(),
        call_id: None,
        auto_resolve_at: None,
    }
}

#[test]
fn question_answer_block_preserves_order_idempotency_and_status_boundaries() {
    use minicode_protocol::sessions::{QuestionAnswer, QuestionAnswerItem};

    let mut session = new_session(claude::ID, "/tmp");
    apply(
        &mut session,
        HarnessEvent::MessageDelta {
            text: "Before".into(),
        },
    );
    let before_id = session.blocks[0].id().to_owned();
    apply(&mut session, HarnessEvent::MessageCompleted);

    apply(
        &mut session,
        HarnessEvent::MessageDelta {
            text: "After".into(),
        },
    );
    assert_eq!(session.blocks.len(), 2);

    let answer = QuestionAnswer {
        title: Some("Scope".into()),
        agent_id: None,
        agent_name: None,
        answered_at: 42,
        items: vec![QuestionAnswerItem {
            header: None,
            prompt: "Which file?".into(),
            selected: vec!["a.ts".into()],
            custom: None,
            files: Vec::new(),
        }],
    };
    let inserted = insert_question_answer(
        &mut session,
        "qa-1".into(),
        Some(&before_id),
        answer.clone(),
    );
    assert!(inserted.fields);
    assert_eq!(inserted.ids, vec!["qa-1"]);

    let duplicate = insert_question_answer(
        &mut session,
        "qa-1".into(),
        Some(&before_id),
        answer.clone(),
    );
    assert!(duplicate.is_empty());

    let second = insert_question_answer(&mut session, "qa-2".into(), Some(&before_id), answer);
    assert!(second.fields);
    assert_eq!(second.ids, vec!["qa-2"]);

    assert_eq!(session.blocks.len(), 4);
    assert_eq!(session.blocks[0].id(), before_id);
    assert_eq!(session.blocks[1].id(), "qa-1");
    assert_eq!(session.blocks[2].id(), "qa-2");
    assert_eq!(system_at(&session, 1).text, "Answered question");
    assert!(matches!(
        &*session.blocks[3],
        Block::Assistant(reply) if reply.text == "After"
    ));

    apply(
        &mut session,
        HarnessEvent::MessageDelta {
            text: " more".into(),
        },
    );
    assert!(matches!(
        &*session.blocks[3],
        Block::Assistant(reply) if reply.text == "After more"
    ));

    let mut after_qa = session.clone();
    after_qa.blocks.truncate(2);
    apply(
        &mut after_qa,
        HarnessEvent::Status {
            text: "Answered question".into(),
        },
    );
    assert_eq!(after_qa.blocks.len(), 3);
    assert!(system_at(&after_qa, 2).question_answer.is_none());
    assert_eq!(system_at(&after_qa, 2).text, "Answered question");

    let status_id = after_qa.blocks[2].id().to_owned();
    insert_question_answer(
        &mut after_qa,
        "qa-3".into(),
        Some(&status_id),
        test_question_answer(),
    );
    let changed = apply(&mut after_qa, status("Answered question"));
    assert!(changed.is_empty());
    assert_eq!(after_qa.blocks.len(), 4);
    assert!(system_at(&after_qa, 3).question_answer.is_some());
}

#[test]
fn question_answer_drops_missing_anchor_or_post_reset_late_insert() {
    use minicode_protocol::sessions::{QuestionAnswer, QuestionAnswerItem};

    let answer = QuestionAnswer {
        title: None,
        agent_id: None,
        agent_name: None,
        answered_at: 42,
        items: vec![QuestionAnswerItem {
            header: None,
            prompt: "Private?".into(),
            selected: vec!["Yes".into()],
            custom: None,
            files: Vec::new(),
        }],
    };

    let mut rolled_back = new_session(claude::ID, "/tmp");
    send(&mut rolled_back, "New conversation after rollback", 1);
    let skipped_missing = insert_question_answer(
        &mut rolled_back,
        "qa-stale-1".into(),
        Some("deleted-anchor"),
        answer.clone(),
    );
    assert!(skipped_missing.is_empty());
    assert_eq!(rolled_back.blocks.len(), 1);

    let skipped_none_nonempty =
        insert_question_answer(&mut rolled_back, "qa-stale-2".into(), None, answer.clone());
    assert!(skipped_none_nonempty.is_empty());
    assert_eq!(rolled_back.blocks.len(), 1);

    let mut reset = new_session(claude::ID, "/tmp");
    send(&mut reset, "Before reset", 1);
    let anchor = reset.blocks[0].id().to_owned();
    reset.blocks.push(Arc::new(Block::System(SystemBlock {
        id: "reset-notice".into(),
        text: "Reset".into(),
        notice: Some(NoticeKind::Reset),
        interjection: None,
        auth_required: false,
        start_timed_out: false,
        question_answer: None,
    })));
    send(&mut reset, "After reset", 2);
    let skipped_reset =
        insert_question_answer(&mut reset, "qa-stale-3".into(), Some(&anchor), answer);
    assert!(skipped_reset.is_empty());
    assert_eq!(reset.blocks.len(), 3);
}

#[test]
fn answer_card_preserves_stream_identity_through_deltas_snapshots_and_completion() {
    let answer = test_question_answer();
    for (open, append, snapshot, complete, expected_role) in [
        (
            delta("Before"),
            delta(" after"),
            HarnessEvent::MessageSnapshot {
                text: "Before after.".into(),
            },
            HarnessEvent::MessageCompleted,
            "assistant",
        ),
        (
            thinking("Before"),
            thinking(" after"),
            HarnessEvent::ReasoningSnapshot {
                text: "Before after.".into(),
            },
            HarnessEvent::ReasoningCompleted,
            "reasoning",
        ),
    ] {
        let mut session = new_session(codex::ID, "/tmp");
        apply(&mut session, open);
        let original = Arc::clone(&session.blocks[0]);
        let inserted = insert_question_answer(
            &mut session,
            "qa-1".into(),
            Some(original.id()),
            answer.clone(),
        );
        assert_eq!(inserted.ids, ["qa-1"]);
        assert!(Arc::ptr_eq(&session.blocks[0], &original));
        assert_eq!(streams(&session), [true, false]);

        apply(&mut session, status("Working"));
        apply(&mut session, append);
        assert_eq!(
            texts(&session),
            ["Before after", "Answered question", "Working"]
        );
        apply(&mut session, snapshot.clone());
        assert!(apply(&mut session, snapshot).is_empty());
        assert_eq!(
            texts(&session),
            ["Before after.", "Answered question", "Working"]
        );
        assert_eq!(session.blocks[0].id(), original.id());
        assert_eq!(role(&session.blocks[0]), expected_role);
        assert_eq!(
            system_at(&session, 1).question_answer.as_ref(),
            Some(&answer)
        );

        assert_eq!(apply(&mut session, complete).ids, [original.id()]);
        assert_eq!(streams(&session), [false, false, false]);
    }
}

#[test]
fn answer_card_does_not_absorb_a_new_snapshot_sharing_completed_text() {
    for (first, second) in [
        ("Repeated", "Repeated longer"),
        ("Repeated longer", "Repeated"),
        ("Repeated", "Repeated"),
    ] {
        let mut session = new_session(codex::ID, "/tmp");
        apply(&mut session, delta(first));
        apply(&mut session, HarnessEvent::MessageCompleted);
        let anchor = session.blocks[0].id().to_owned();
        insert_question_answer(
            &mut session,
            "qa-1".into(),
            Some(&anchor),
            test_question_answer(),
        );
        apply(
            &mut session,
            HarnessEvent::MessageSnapshot {
                text: second.into(),
            },
        );
        apply(&mut session, HarnessEvent::MessageCompleted);

        assert_eq!(texts(&session), [first, "Answered question", second]);
        assert_eq!(roles(&session), ["assistant", "system", "assistant"]);
        assert_eq!(streams(&session), [false, false, false]);
        assert_ne!(session.blocks[2].id(), anchor);
    }
}

#[test]
fn a_tool_still_closes_reasoning_behind_an_answer_card() {
    let mut session = new_session(codex::ID, "/tmp");
    apply(&mut session, thinking("Before"));
    let anchor = session.blocks[0].id().to_owned();
    insert_question_answer(
        &mut session,
        "qa-1".into(),
        Some(&anchor),
        test_question_answer(),
    );
    apply(&mut session, started("call", "Read", None, None));
    apply(&mut session, thinking("After"));
    assert_eq!(
        texts(&session),
        ["Before", "Answered question", "Read", "After"]
    );
    assert_eq!(streams(&session), [false, false, true, true]);
}

fn test_question_answer() -> QuestionAnswer {
    use minicode_protocol::sessions::QuestionAnswerItem;

    QuestionAnswer {
        title: None,
        agent_id: None,
        agent_name: None,
        answered_at: 42,
        items: vec![QuestionAnswerItem {
            header: None,
            prompt: "Continue?".into(),
            selected: vec!["Yes".into()],
            custom: None,
            files: Vec::new(),
        }],
    }
}
