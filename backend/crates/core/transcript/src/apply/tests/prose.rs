use super::*;

#[test]
fn keeps_heading_breaks_tables_and_doubled_letters() {
    let chunks = [
        "# Result",
        "\n",
        "\n",
        "book",
        "keeper..\n",
        "\n",
        "| a | b |\n",
        "| --- | --- |\n",
        "| 1 | 2 |",
    ];
    let mut s = new_session(pi::ID, "/tmp");
    for chunk in chunks {
        apply(&mut s, delta(chunk));
    }
    assert_eq!(texts(&s), [chunks.concat()]);
}

#[test]
fn stores_generated_images_as_standalone_blocks() {
    let mut s = new_session(codex::ID, "/tmp");
    apply(
        &mut s,
        HarnessEvent::ImageGenerated {
            item_id: "image_1".into(),
            name: "generated-image".into(),
            alt: Some("A clean product photo".into()),
            image: GeneratedImage::Saved {
                blob_id: "blob-1".into(),
                mime_type: "image/png".into(),
                size: 8,
            },
        },
    );
    assert_eq!(s.blocks.len(), 1);
    let Block::Image(image) = &*s.blocks[0] else {
        panic!("not an image block");
    };
    assert_eq!(
        image.image,
        ImageRef {
            blob_id: "blob-1".into(),
            name: "generated-image".into(),
            mime_type: "image/png".into(),
            size: 8,
            alt: Some("A clean product photo".into()),
        }
    );
}

#[test]
fn does_not_double_a_repeated_snapshot() {
    let mut s = new_session(claude::ID, "/tmp");
    apply(&mut s, delta("I'll read the file"));
    apply(
        &mut s,
        HarnessEvent::MessageSnapshot {
            text: "I'll read the file".into(),
        },
    );
    assert_eq!(texts(&s), ["I'll read the file"]);
}

#[test]
fn continues_open_prose_through_status_rows_then_completes_it() {
    let mut s = new_session(pi::ID, "/tmp");
    apply(&mut s, delta("contributor（"));
    let id = s.blocks[0].id().to_owned();
    apply(&mut s, status("Advisor reviewed this turn"));
    apply(&mut s, delta("邮箱归属链已验证）"));
    assert_eq!(
        texts(&s),
        [
            "contributor（邮箱归属链已验证）",
            "Advisor reviewed this turn"
        ]
    );
    assert_eq!(s.blocks[0].id(), id);
    assert!(is_streaming(&s.blocks[0]));
    apply(&mut s, HarnessEvent::MessageCompleted);
    apply(&mut s, delta("Next message."));
    assert!(!is_streaming(&s.blocks[0]));
    assert_eq!(role(&s.blocks[2]), "assistant");
    assert_eq!(text(&s.blocks[2]), "Next message.");
}

#[test]
fn keeps_adjacent_completed_messages_in_separate_blocks() {
    let mut s = new_session(codex::ID, "/tmp");
    apply(&mut s, delta("- update the notes and commit"));
    apply(&mut s, HarnessEvent::MessageCompleted);
    apply(
        &mut s,
        delta("Connect returned an empty file for one image."),
    );
    apply(&mut s, HarnessEvent::MessageCompleted);
    assert_eq!(
        texts(&s),
        [
            "- update the notes and commit",
            "Connect returned an empty file for one image."
        ]
    );
    assert_eq!(streams(&s), [false, false]);
    assert_ne!(s.blocks[0].id(), s.blocks[1].id());
}

#[test]
fn continues_open_prose_through_many_status_rows() {
    let mut s = new_session(pi::ID, "/tmp");
    apply(&mut s, delta("Hel"));
    let id = s.blocks[0].id().to_owned();
    for line in ["A", "B", "C", "D", "E"] {
        apply(&mut s, status(line));
    }
    apply(&mut s, delta("lo"));
    assert_eq!(s.blocks[0].id(), id);
    assert_eq!(text(&s.blocks[0]), "Hello");
    assert!(is_streaming(&s.blocks[0]));
    assert_eq!(
        roles(&s).iter().filter(|role| **role == "system").count(),
        5
    );
}

#[test]
fn continues_reasoning_across_status_but_seals_it_at_a_tool() {
    let mut s = new_session(pi::ID, "/tmp");
    apply(&mut s, thinking("Think"));
    apply(&mut s, status("Reviewing"));
    apply(&mut s, thinking(" more"));
    assert_eq!(text(&s.blocks[0]), "Think more");
    assert!(is_streaming(&s.blocks[0]));
    apply(&mut s, started("call", "Read", None, None));
    assert!(!is_streaming(&s.blocks[0]));
    apply(&mut s, status("Waiting"));
    apply(&mut s, updated("call", None, None, Some("completed")));
    assert_eq!(roles(&s).iter().filter(|role| **role == "tool").count(), 1);
    let call = tool(&s, "call");
    assert!(!call.streaming);
    assert_eq!(call.status.as_deref(), Some("completed"));
    apply(&mut s, thinking("New thought"));
    assert_eq!(role(last(&s)), "reasoning");
    assert_eq!(text(last(&s)), "New thought");
}

#[test]
fn a_follow_up_leaves_the_in_flight_reply_open() {
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "build it", 0);
    apply(&mut s, delta("Working on it"));
    steer(&mut s, "focus on tests");
    assert!(is_streaming(&s.blocks[1]));
    apply(&mut s, delta("On the tests"));
    assert_eq!(
        texts(&s),
        [
            "build it",
            "Working on it",
            "focus on tests",
            "On the tests"
        ]
    );
    assert_eq!(streams(&s), [false, true, false, true]);
    assert_eq!(user_at(&s, 2).started_at, None);
    apply(&mut s, HarnessEvent::MessageCompleted);
    assert_eq!(streams(&s), [false, false, false, false]);
}

#[test]
fn records_when_a_limited_turn_can_resume() {
    let mut s = new_session(codex::ID, "/tmp");
    apply(
        &mut s,
        HarnessEvent::UsageLimited {
            resets_at: Some(5_000),
            window: None,
        },
    );
    assert_eq!(
        s.usage_limit,
        Some(UsageLimit {
            resets_at: Some(5_000),
            resume_at_reset: false,
            rotation_error: None,
            account_block: None
        })
    );
    let mut unknown = new_session(codex::ID, "/tmp");
    apply(
        &mut unknown,
        HarnessEvent::UsageLimited {
            resets_at: None,
            window: None,
        },
    );
    assert_eq!(unknown.usage_limit, Some(UsageLimit::default()));
}

#[test]
fn an_account_that_refused_the_turn_is_recorded_as_blocked_without_a_reset() {
    let mut s = new_session(codex::ID, "/tmp");
    apply(
        &mut s,
        HarnessEvent::AccountBlocked {
            reason: minicode_protocol::accounts::UsageFailureReason::CreditsExhausted,
        },
    );
    assert_eq!(
        s.usage_limit,
        Some(UsageLimit {
            account_block: Some(minicode_protocol::accounts::UsageFailureReason::CreditsExhausted),
            ..UsageLimit::default()
        })
    );
}

#[test]
fn keeps_one_row_when_the_same_status_repeats() {
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "go", 0);
    apply(&mut s, status("Retrying in 3s"));
    apply(&mut s, status("Retrying in 3s"));
    assert_eq!(texts(&s), ["go", "Retrying in 3s"]);
}

#[test]
fn still_appends_a_status_that_differs() {
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "go", 0);
    apply(&mut s, status("Retrying"));
    apply(&mut s, status("Compacting"));
    assert_eq!(roles(&s), ["user", "system", "system"]);
}

#[test]
fn ignores_blank_status_text() {
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "go", 0);
    apply(&mut s, status("  "));
    assert_eq!(roles(&s), ["user"]);
}

fn conversation() -> Session {
    let mut s = new_session(codex::ID, "/repo");
    s.blocks = vec![
        Arc::new(user_block("user", "Help", None)),
        Arc::new(Block::Assistant(AssistantBlock {
            id: "reply".into(),
            text: "Hello".into(),
            streaming: true,
        })),
    ];
    s
}

fn fold(session: &mut Session, events: &[HarnessEvent]) -> ChangedBlocks {
    let mut changed = ChangedBlocks::default();
    for event in events {
        changed.merge(apply_harness_event(session, event));
    }
    changed
}

#[test]
fn preserves_snapshots_tokens_whitespace_and_boundaries() {
    let events = [
        delta(" "),
        HarnessEvent::MessageSnapshot {
            text: "Hello world".into(),
        },
        HarnessEvent::MessageSnapshot {
            text: "Hello world".into(),
        },
        delta("\n"),
        delta("\n"),
        status("Working"),
        delta("Next paragraph"),
        delta("."),
        HarnessEvent::MessageCompleted,
        delta("New message"),
        delta("!"),
        thinking(""),
        thinking("Think"),
        HarnessEvent::ReasoningSnapshot {
            text: "Think carefully".into(),
        },
        HarnessEvent::ReasoningCompleted,
        started("read", "Read", None, None),
        approval("1", Some("read"), "Read", None),
        HarnessEvent::ApprovalResolved {
            request_id: RequestId("1".into()),
            decision: ApprovalDecision::Allow,
        },
        updated("read", None, None, Some("completed")),
        delta("Done"),
        delta("."),
    ];
    let start = conversation();
    let mut s = start.clone();
    let changed = fold(&mut s, &events);

    assert_eq!(
        roles(&s),
        [
            "user",
            "assistant",
            "system",
            "assistant",
            "reasoning",
            "tool",
            "assistant"
        ]
    );
    assert_eq!(
        texts(&s),
        [
            "Help",
            "Hello world\n\nNext paragraph.",
            "Working",
            "New message!",
            "Think carefully",
            "Read",
            "Done."
        ]
    );
    assert_eq!(
        streams(&s),
        [false, false, false, false, false, false, true]
    );
    let read = tool(&s, "read");
    assert_eq!(read.status.as_deref(), Some("completed"));
    assert_eq!(
        read.approval,
        Some(ToolApproval {
            request_id: RequestId("1".into()),
            decided: Some(ApprovalDecision::Allow),
        })
    );
    assert_eq!(text(&start.blocks[1]), "Hello");

    let differs: Vec<&str> = s
        .blocks
        .iter()
        .filter(|block| {
            !start
                .blocks
                .iter()
                .any(|old| old.id() == block.id() && **old == ***block)
        })
        .map(|block| block.id())
        .collect();
    assert_eq!(changed.ids, differs);
    assert!(!changed.fields);
    assert!(Arc::ptr_eq(&start.blocks[0], &s.blocks[0]));
}

#[test]
fn does_not_treat_token_fragments_as_a_snapshot() {
    let mut s = conversation();
    s.blocks[1] = Arc::new(Block::Assistant(AssistantBlock {
        id: "reply".into(),
        text: "abc".into(),
        streaming: true,
    }));
    fold(&mut s, &[delta("a"), delta("bc")]);
    assert_eq!(text(&s.blocks[1]), "abcabc");
}

#[test]
fn retains_identity_for_empty_reasoning_and_repeated_snapshots() {
    for events in [
        vec![],
        vec![thinking(""), thinking("")],
        vec![
            HarnessEvent::MessageSnapshot {
                text: "Hello".into(),
            },
            HarnessEvent::MessageSnapshot {
                text: "Hello".into(),
            },
        ],
    ] {
        let start = conversation();
        let mut s = start.clone();
        let changed = fold(&mut s, &events);
        assert!(changed.is_empty(), "{events:?}");
        assert_shared(&start.blocks, &s.blocks);
        assert_eq!(s, start);
    }
}

#[test]
fn long_histories_share_every_history_block() {
    let events: Vec<HarnessEvent> = (0..64)
        .map(|index| delta(&format!(" token-{index}")))
        .collect();
    for _ in 0..10 {
        let mut start = conversation();
        let history = (0..2_000).map(|index| {
            Arc::new(user_block(
                &format!("history-{index}"),
                &format!("History {index}"),
                None,
            ))
        });
        start.blocks.splice(0..0, history);
        let mut s = start.clone();
        let changed = fold(&mut s, &events);
        for index in 0..2_001 {
            assert!(
                Arc::ptr_eq(&start.blocks[index], &s.blocks[index]),
                "block {index}"
            );
        }
        assert_eq!(changed.ids, ["reply"]);
        assert!(text(last(&s)).ends_with(" token-63"));
    }
}

#[test]
fn returns_no_changed_ids_when_event_changes_nothing() {
    let mut s = new_session(claude::ID, "/repo");
    send(&mut s, "go", 0);
    let setup = [
        HarnessEvent::TurnStarted {
            provider_turn_id: "turn-1".into(),
        },
        HarnessEvent::Context {
            used: Some(10),
            window: Some(100),
        },
        HarnessEvent::TurnMetrics(TurnMetrics {
            input_tokens: Some(5),
            ..TurnMetrics::default()
        }),
        HarnessEvent::UsageLimited {
            resets_at: Some(9),
            window: None,
        },
        asked(None),
        tasks(None, vec![item(None, "Inspect", TaskStatus::InProgress)]),
        started("c1", "Read src/a.ts", Some("read"), Some("in_progress")),
        updated("c1", None, None, Some("completed")),
        started("c2", "Run npm test", Some("execute"), Some("pending")),
        approval("7", Some("c2"), "Run npm test", Some("execute")),
        delta("Hello"),
        status("Working"),
    ];
    fold(&mut s, &setup);

    let repeats = [
        status("Working"),
        HarnessEvent::MessageSnapshot {
            text: "Hello".into(),
        },
        thinking(""),
        HarnessEvent::ReasoningCompleted,
        updated("c1", None, None, Some("completed")),
        approval("7", Some("c2"), "Run npm test", Some("execute")),
        HarnessEvent::ApprovalResolved {
            request_id: RequestId("404".into()),
            decision: ApprovalDecision::Allow,
        },
        asked(None),
        HarnessEvent::QuestionUpdated {
            request_id: RequestId("404".into()),
            auto_resolve_at: Some(1),
        },
        HarnessEvent::QuestionResolved {
            request_id: RequestId("404".into()),
            decision: QuestionDecision::Answered,
        },
        step("missing", "s1", AgentStepKind::Tool, "ls", None),
        HarnessEvent::TurnStarted {
            provider_turn_id: "turn-1".into(),
        },
        HarnessEvent::Context {
            used: Some(10),
            window: None,
        },
        HarnessEvent::TurnMetrics(TurnMetrics::default()),
        HarnessEvent::UsageLimited {
            resets_at: Some(9),
            window: None,
        },
        HarnessEvent::BackgroundUpdated {
            tasks: Vec::new(),
            agents: 0,
        },
        HarnessEvent::RetryUpdated { text: None },
        HarnessEvent::ConfigChanged {
            model: None,
            model_settings: BTreeMap::new(),
        },
        tasks(None, vec![item(None, "Inspect", TaskStatus::InProgress)]),
        HarnessEvent::ImageGenerated {
            item_id: "image".into(),
            name: "image".into(),
            alt: None,
            image: GeneratedImage::Inline {
                data: "aGk=".into(),
            },
        },
    ];
    for event in repeats {
        let before = s.clone();
        let changed = apply_harness_event(&mut s, &event);
        assert!(changed.is_empty(), "{event:?} reported {changed:?}");
        assert_shared(&before.blocks, &s.blocks);
        assert_eq!(s, before, "{event:?}");
    }

    stop_streaming(&mut s, 50);
    let before = s.clone();
    let changed = stop_streaming(&mut s, 60);
    assert!(changed.is_empty(), "a second stop reported {changed:?}");
    assert_shared(&before.blocks, &s.blocks);
}

#[test]
fn a_text_delta_clones_at_most_one_block() {
    let mut s = new_session(claude::ID, "/repo");
    for index in 0..999 {
        s.blocks.push(Arc::new(user_block(
            &format!("history-{index}"),
            &format!("History {index}"),
            None,
        )));
    }
    apply(&mut s, delta("Hello"));
    assert_eq!(s.blocks.len(), 1_000);
    let kept = s.blocks.clone();

    let changed = apply(&mut s, delta(" world"));

    let shared = kept
        .iter()
        .zip(&s.blocks)
        .filter(|(old, new)| Arc::ptr_eq(old, new))
        .count();
    assert_eq!(shared, 999);
    assert!(!Arc::ptr_eq(&kept[999], &s.blocks[999]));
    assert_eq!(changed.ids, [s.blocks[999].id()]);
    assert!(!changed.fields);
    assert_eq!(text(&kept[999]), "Hello");
    assert_eq!(text(&s.blocks[999]), "Hello world");
}

#[test]
fn merged_changes_name_each_block_once_in_first_change_order() {
    let mut changed = ChangedBlocks {
        ids: vec!["a".into(), "b".into()],
        fields: false,
    };
    changed.merge(ChangedBlocks {
        ids: vec!["b".into(), "c".into()],
        fields: true,
    });
    changed.merge(ChangedBlocks::default());
    assert_eq!(changed.ids, ["a", "b", "c"]);
    assert!(changed.fields);
    assert!(ChangedBlocks::default().is_empty());
}

#[test]
fn punctuation_only_replies_are_dropped_when_they_close() {
    let mut s = new_session(claude::ID, "/tmp");
    send(&mut s, "go", 1);
    apply(&mut s, delta("."));
    let id = s.blocks[1].id().to_owned();
    let changed = apply(&mut s, started("read-1", "Read README.md", None, None));
    assert!(!changed.ids.contains(&id) && changed.fields, "{changed:?}");
    apply(&mut s, delta("…"));
    apply(&mut s, started("read-2", "Read index.ts", None, None));
    apply(&mut s, delta(" . "));
    apply(&mut s, HarnessEvent::MessageCompleted);
    apply(&mut s, delta("—"));
    stop_streaming(&mut s, 2);
    let roles: Vec<&str> = s.blocks.iter().map(|block| role(block)).collect();
    assert_eq!(roles, ["user", "tool", "tool"]);
    for text in ["OK.", "42", "👍"] {
        apply(&mut s, delta(text));
        apply(&mut s, HarnessEvent::MessageCompleted);
    }
    assert_eq!(texts(&s)[3..], ["OK.", "42", "👍"]);
}
