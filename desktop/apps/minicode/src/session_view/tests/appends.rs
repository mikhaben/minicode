use super::*;
use crate::transcript::Transcript;
use minicode_connection::minicode_protocol::sessions::{
    HostSession, SessionAppend, SessionStatus, SessionSync,
};

const TURNS: usize = 400;

fn running() -> HostSession {
    let mut blocks: Vec<serde_json::Value> = (0..TURNS)
        .flat_map(|turn| {
            [
                json!({"id": format!("u{turn}"), "role": "user", "text": format!("Prompt {turn}"),
                    "turn": {"runId": format!("r{turn}"), "state": "settled"}}),
                json!({"id": format!("t{turn}"), "role": "tool", "title": "Read",
                    "kind": "read", "status": "completed"}),
                json!({"id": format!("a{turn}"), "role": "assistant", "text": "Done."}),
            ]
        })
        .collect();
    blocks.extend([
        json!({"id": "open", "role": "user", "text": "Go",
            "turn": {"runId": "open", "state": "running"}}),
        json!({"id": "thought", "role": "reasoning", "text": "Hm"}),
        json!({"id": "first", "role": "assistant", "text": "Looking"}),
        json!({"id": "call", "role": "tool", "title": "Bash", "kind": "execute", "status": "completed"}),
        json!({"id": "blank", "role": "assistant", "text": " "}),
        json!({"id": "tail", "role": "assistant", "text": "So"}),
    ]);
    let Ok(Step::Snapshot {
        data: SessionSync::Snapshot { mut value, .. },
        ..
    }) = snapshot(json!(blocks))
    else {
        panic!("a session snapshot");
    };
    value.status = SessionStatus::Running;
    value.run_id = Some("open".into());
    value.session.busy = true;
    value
}

fn append(
    view: &mut SessionView,
    id: &str,
    text: &str,
    change: impl FnOnce(&mut HostSession),
    cx: &mut Context<SessionView>,
) {
    let mut value = view.live.value().expect("a session").clone();
    let from = value
        .session
        .blocks
        .iter()
        .find_map(|block| match block.as_ref() {
            Block::Assistant(reply) if reply.id == id => Some(&reply.text),
            Block::Reasoning(thought) if thought.id == id => Some(&thought.text),
            _ => None,
        })
        .expect("a growing block")
        .encode_utf16()
        .count() as u64;
    let base = value.revision;
    value.revision += 1;
    value.session.blocks.clear();
    change(&mut value);
    view.step(
        Ok(Step::Event {
            data: SessionSync::Delta {
                base,
                value,
                block_ids: None,
                blocks: Vec::new(),
                appends: vec![SessionAppend {
                    block_id: id.into(),
                    from,
                    append: text.into(),
                }],
            },
            cursor: "append".into(),
        }),
        cx,
    );
}

fn counted(stats: &gpui::frame_stats::FrameStats, name: &str) -> u32 {
    stats
        .counters
        .iter()
        .find(|(counter, _)| *counter == name)
        .map_or(0, |(_, count)| *count)
}

fn assert_like_a_fresh_transcript(view: &SessionView, step: &str) {
    let host = view.live.value().expect("a session");
    let mut fresh = Transcript::default();
    fresh.sync(host);
    let grown = &view.transcript;
    assert_eq!(grown.turns(), fresh.turns(), "{step}: turns");
    let keys = |transcript: &Transcript| -> Vec<String> {
        transcript
            .feed()
            .rows()
            .iter()
            .map(|row| row.key.clone())
            .collect()
    };
    assert_eq!(keys(grown), keys(&fresh), "{step}: rows");
    for block in &host.session.blocks {
        assert_eq!(
            grown.row_of_block(block.id()),
            fresh.row_of_block(block.id()),
            "{step}: the row of {}",
            block.id()
        );
        assert_eq!(
            grown.prepared_text(block.id()),
            fresh.prepared_text(block.id()),
            "{step}: the text of {}",
            block.id()
        );
    }
    assert_eq!(
        grown.ticking_statuses(),
        fresh.ticking_statuses(),
        "{step}: live lines"
    );
    assert_eq!(
        view.builtin_runs,
        minicode_app_client::rules::builtin_runs::builtin_runs_of(host),
        "{step}: subagents"
    );
    let prompts: Vec<_> = view
        .prompts
        .iter()
        .map(|prompt| (prompt.id.clone(), prompt.row))
        .collect();
    let expected: Vec<_> = prompt_blocks(&host.session.blocks)
        .into_iter()
        .map(|block| (block.id.clone(), fresh.row_of_block(&block.id)))
        .collect();
    assert_eq!(prompts, expected, "{step}: prompts");
}

#[gpui::test]
fn appended_text_leaves_the_transcript_a_fresh_one_would_show(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.seed(running(), cx));
    settle(opened.cx);
    for (id, text) in [
        ("tail", " the module"),
        ("first", " at it."),
        ("thought", "mm, wait"),
        ("blank", "Now it speaks."),
        ("tail", "\n\n```rust\nfn main() {}\n```\n"),
        ("a7", " An older reply grew."),
    ] {
        opened
            .view
            .update(opened.cx, |view, cx| append(view, id, text, |_| {}, cx));
        settle(opened.cx);
        opened.view.read_with(opened.cx, |view, cx| {
            assert_like_a_fresh_transcript(view, id);
            assert_eq!(
                view.composer.read(cx).queue_source(cx),
                view.live.value(),
                "{id}: the session the queued messages follow"
            );
        });
    }
}

#[gpui::test]
fn appended_text_visits_only_its_own_turn_of_a_long_history(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.seed(running(), cx));
    settle(opened.cx);
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    opened.view.update(opened.cx, |view, cx| {
        append(
            view,
            "tail",
            " more",
            |host| host.session.context = None,
            cx,
        );
        append(view, "thought", " more", |_| {}, cx);
    });
    opened.cx.run_until_parked();
    let stats = gpui::frame_stats::take();
    assert_eq!(counted(&stats, "session preparations"), 1);
    assert_eq!(counted(&stats, "transcript input blocks"), 2);
    assert_eq!(counted(&stats, "document turns visited"), 1);
    assert_eq!(counted(&stats, "image turns visited"), 1);
    assert_eq!(counted(&stats, "prompt row queries"), 0);
    assert_eq!(counted(&stats, "limit turns visited"), 0);
}

#[gpui::test]
fn a_header_change_beside_appended_text_reaches_the_transcript(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.seed(running(), cx));
    settle(opened.cx);
    opened.view.update(opened.cx, |view, cx| {
        append(view, "tail", " one", |_| {}, cx);
        append(
            view,
            "tail",
            " two",
            |host| host.session.provider_retry = Some("Retrying".into()),
            cx,
        );
        append(view, "tail", " three", |_| {}, cx);
    });
    settle(opened.cx);
    opened.view.read_with(opened.cx, |view, _| {
        assert_like_a_fresh_transcript(view, "a retry between appends");
        assert_eq!(
            view.transcript.prepared_text("tail"),
            Some("So one two three")
        );
    });
}

const REPAIRED: &str = "pnpm check";

fn with_a_restored_shell_call() -> HostSession {
    let Ok(Step::Snapshot {
        data: SessionSync::Snapshot { mut value, .. },
        ..
    }) = snapshot(json!([
        { "id": "prompt", "role": "user", "text": "Check" },
        { "id": "shell", "role": "tool", "kind": "execute", "callId": "call-shell",
          "title": "Shell", "status": "completed" },
        { "id": "reply", "role": "assistant", "text": "It" }
    ]))
    else {
        panic!("a session snapshot");
    };
    value.session.provider_session_id = Some("provider".into());
    value
}

fn shell_title(view: &SessionView) -> String {
    view.transcript
        .turns()
        .iter()
        .filter_map(|turn| match turn {
            minicode_app_client::rules::session_turns::Turn::Agent(turn) => Some(&turn.blocks),
            _ => None,
        })
        .flatten()
        .find(|block| block.id() == "shell")
        .map(|block| minicode_app_client::rules::turn_items::block_text(block).to_owned())
        .expect("the shell call")
}

#[gpui::test]
fn appended_text_keeps_and_takes_the_restored_command_of_a_shell_call(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.seed(with_a_restored_shell_call(), cx);
        view.shell_history = Default::default();
        let request = view
            .shell_history
            .request(&view.machine.id.0, view.live.value().expect("a session"))
            .expect("a placeholder to restore");
        let commands = [("call-shell".to_owned(), REPAIRED.to_owned())].into();
        assert!(view.shell_history.finish(&request, Ok(commands)));
        assert_eq!(shell_title(view), "Shell");
        append(view, "reply", " passed", |_| {}, cx);
    });
    settle(opened.cx);
    opened.view.read_with(opened.cx, |view, _| {
        assert_eq!(shell_title(view), REPAIRED, "commands that arrived late");
    });
    opened.view.update(opened.cx, |view, cx| {
        view.dispatch_prepared(
            "On its way".into(),
            Vec::new(),
            FollowUpBehavior::Steer,
            FollowUpMethod::Send,
            None,
            cx,
        );
        append(view, "reply", ".", |_| {}, cx);
    });
    opened.cx.update(|_, _| {});
    opened.view.read_with(opened.cx, |view, _| {
        assert_eq!(
            view.transcript.turns().len(),
            3,
            "the sent prompt shows beside the growing reply"
        );
        assert_eq!(shell_title(view), REPAIRED, "a prompt on its way");
        assert_eq!(view.transcript.prepared_text("reply"), Some("It passed."));
    });
}
