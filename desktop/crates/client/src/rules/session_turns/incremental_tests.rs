use super::*;
use serde_json::json;
use std::cell::Cell;

thread_local! {
    static PREPARED: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn prepared() {
    PREPARED.with(|count| count.set(count.get() + 1));
}

fn block(value: serde_json::Value) -> Arc<Block> {
    Arc::new(serde_json::from_value(value).expect("synthetic turn block"))
}

fn session() -> Session {
    serde_json::from_value(json!({
        "id": "s", "cwd": "/w", "harness": "claude", "model": "m",
        "modelSettings": {}, "title": "Test", "runtimeMode": "supervised", "busy": true
    }))
    .expect("synthetic grouping session")
}

fn history() -> Vec<Arc<Block>> {
    (0..100)
        .flat_map(|index| {
            [
                block(
                    json!({"id": format!("u{index}"), "role": "user", "text": "Ask",
                    "turn": {"runId": format!("r{index}"), "state": "settled"}}),
                ),
                block(json!({"id": format!("a{index}"), "role": "assistant", "text": "Answer"})),
            ]
        })
        .collect()
}

#[test]
fn streaming_reprepares_only_the_affected_group_without_losing_copy_or_requests() {
    let mut blocks = history();
    let session = session();
    let previous = group_turns(&blocks, &session, None);
    blocks[199] = block(json!({"id": "a99", "role": "assistant", "text": "Answer appended"}));
    blocks.push(block(
        json!({"id": "approval", "role": "approval", "text": "Allow?",
        "requestId": "approve"}),
    ));
    PREPARED.with(|count| count.set(0));
    let next = group_turns(&blocks, &session, Some(&previous));
    assert_eq!(
        next.list.as_ref(),
        group_turns(&blocks, &session, None).list.as_ref()
    );
    let Turn::Agent(last) = next.list.last().expect("last grouped reply") else {
        panic!("reply")
    };
    assert_eq!(last.copy_text, "Answer appended");
    assert!(
        matches!(&last.request, Some(TurnRequest::Approval(request)) if request.request_id.0 == "approve")
    );
    for (old, new) in previous.list.iter().zip(next.list.iter()).take(198) {
        assert!(old.same(new));
    }
}

#[test]
fn a_tail_append_does_not_rebuild_hidden_groups() {
    let mut blocks = history();
    let session = session();
    let previous = group_turns(&blocks, &session, None);
    blocks[199] = block(json!({"id": "a99", "role": "assistant", "text": "Answer appended"}));
    PREPARED.with(|count| count.set(0));
    let _ = group_turns(&blocks, &session, Some(&previous));
    PREPARED.with(|count| assert_eq!(count.get(), 1));
}

#[test]
fn edits_reorders_steers_removals_and_context_changes_match_a_fresh_projection() {
    let mut blocks = history();
    let mut session = session();
    let mut previous = group_turns(&blocks, &session, None);
    for step in 0..8 {
        match step {
            0 => blocks[1] = block(json!({"id":"a0", "role":"assistant", "text":"Edited"})),
            1 => blocks.swap(4, 6),
            2 => blocks.insert(
                3,
                block(json!({"id":"steer", "role":"user", "text":"Smaller"})),
            ),
            3 => blocks.truncate(40),
            4 => blocks.push(block(json!({"id":"next", "role":"user", "text":"Next",
                "turn":{"runId":"next", "state":"running"}}))),
            5 => {
                session.model = "new-model".into();
                session.cwd = "/other".into();
            }
            6 => {
                session.busy = false;
                blocks.clear();
            }
            _ => blocks = history(),
        }
        let next = group_turns(&blocks, &session, Some(&previous));
        let changes = next.changes_since(Some(&previous));
        let mut reconstructed = previous.list.as_ref().clone();
        reconstructed.splice(changes.old, next.list[changes.new].iter().cloned());
        assert_eq!(reconstructed, *next.list, "changed interval at step {step}");
        assert_eq!(
            next.list.as_ref(),
            group_turns(&blocks, &session, None).list.as_ref(),
            "step {step}"
        );
        previous = next;
    }
}

#[test]
fn changed_turn_intervals_exclude_the_unchanged_history_and_include_local_prompts() {
    let mut blocks = history();
    let session = session();
    let previous = group_turns(&blocks, &session, None);
    assert_eq!(
        previous.changes_since(None),
        TurnChanges {
            old: 0..0,
            new: 0..200
        }
    );
    assert_eq!(
        previous.changes_since(Some(&previous)),
        TurnChanges {
            old: 200..200,
            new: 200..200
        }
    );
    blocks[199] = block(json!({"id":"a99","role":"assistant","text":"More"}));
    let next = group_turns(&blocks, &session, Some(&previous));
    assert_eq!(
        next.changes_since(Some(&previous)),
        TurnChanges {
            old: 199..200,
            new: 199..200
        }
    );
    let prompt = Arc::new(sent_turn("local", "Local", Vec::new(), None));
    let overlaid = next
        .clone()
        .with_sent_prompts(&[prompt], &Default::default());
    assert_eq!(
        overlaid.changes_since(Some(&next)),
        TurnChanges {
            old: 200..200,
            new: 200..201
        }
    );
    assert_eq!(
        next.changes_since(Some(&overlaid)),
        TurnChanges {
            old: 200..201,
            new: 200..200
        }
    );
}

fn said(id: &str, role: &str, text: &str) -> Arc<Block> {
    block(json!({"id": id, "role": role, "text": text}))
}

#[test]
fn grown_text_matches_a_fresh_projection_and_rebuilds_only_its_own_group() {
    let mut blocks = history();
    blocks.extend([
        block(json!({"id": "open", "role": "user", "text": "Go",
            "turn": {"runId": "open", "state": "running"}})),
        said("thought", "reasoning", "Hm"),
        said("before", "assistant", "First"),
        said("steer", "user", "Shorter"),
        said("after", "assistant", "Second"),
    ]);
    let session = session();
    let mut turns = group_turns(&blocks, &session, None);
    for (step, (index, role)) in [
        (204, "assistant"),
        (202, "assistant"),
        (201, "reasoning"),
        (204, "assistant"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = blocks[index].id().to_owned();
        blocks[index] = said(&id, role, &format!("Grown at step {step}"));
        let before = turns.list.as_ref().clone();
        PREPARED.with(|count| count.set(0));
        let grown = turns
            .grow(std::slice::from_ref(&blocks[index]), &session)
            .unwrap_or_else(|_| panic!("step {step} only extends text"));
        PREPARED.with(|count| assert_eq!(count.get(), 1, "step {step}"));
        assert_eq!(
            grown.turns.list.as_ref(),
            group_turns(&blocks, &session, None).list.as_ref(),
            "step {step}"
        );
        assert_eq!(grown.replaced, before[grown.changes.old.clone()]);
        let mut reconstructed = before.clone();
        reconstructed.splice(
            grown.changes.old.clone(),
            grown.turns.list[grown.changes.new.clone()].iter().cloned(),
        );
        assert!(
            reconstructed
                .iter()
                .zip(grown.turns.list.iter())
                .all(|(a, b)| a.same(b)),
            "the changes at step {step} miss a replaced turn"
        );
        assert!(grown.changes.old.start >= 200, "history stays as it was");
        turns = grown.turns;
    }
}

#[test]
fn several_texts_grown_at_once_reach_every_group_they_touch() {
    let mut blocks = history();
    let session = session();
    let turns = group_turns(&blocks, &session, None);
    let texts: Vec<_> = [199, 191]
        .map(|index| {
            let id = blocks[index].id().to_owned();
            blocks[index] = said(&id, "assistant", "Both grew");
            blocks[index].clone()
        })
        .into();
    let Ok(grown) = turns.grow(&texts, &session) else {
        panic!("both texts only grew");
    };
    assert_eq!(
        grown.turns.list.as_ref(),
        group_turns(&blocks, &session, None).list.as_ref()
    );
    assert_eq!(grown.changes.old, 191..200);
}

#[test]
fn growth_is_refused_where_more_than_text_may_have_changed() {
    let blocks = history();
    let session = session();
    let turns = group_turns(&blocks, &session, None);
    let refused = |turns: &Turns, texts: &[Arc<Block>], session: &Session| {
        turns.clone().grow(texts, session).is_err()
    };
    let text = said("a99", "assistant", "More");
    assert!(!refused(&turns, std::slice::from_ref(&text), &session));
    assert!(refused(&turns, &[], &session));
    for other in [
        said("a99", "reasoning", "More"),
        said("new", "assistant", "More"),
        said("u99", "user", "Edited"),
    ] {
        assert!(refused(&turns, &[text.clone(), other], &session));
    }
    let moved = Session {
        cwd: "/other".into(),
        ..session.clone()
    };
    assert!(refused(&turns, std::slice::from_ref(&text), &moved));
    let prompt = Arc::new(sent_turn("local", "Local", Vec::new(), None));
    let overlaid = turns.with_sent_prompts(&[prompt], &Default::default());
    assert!(refused(&overlaid, std::slice::from_ref(&text), &session));
}
