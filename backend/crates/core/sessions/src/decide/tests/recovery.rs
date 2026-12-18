use super::*;

#[test]
fn a_recovered_user_stop_keeps_the_turn_and_pauses_its_queue() {
    let (current, run_id) = running("s1");
    let message = QueuedMessage {
        id: "u1".into(),
        text: "Work".into(),
        attachments: Vec::new(),
        note_card: None,
        ci_context: None,
        follow_up: None,
        ..QueuedMessage::default()
    };
    let mut crashed = current.value;
    crashed.session.provider_session_id = Some("conversation".into());
    crashed.session.queued_messages.push(QueuedMessage {
        id: "followup".into(),
        text: "Next".into(),
        attachments: Vec::new(),
        note_card: None,
        ci_context: None,
        follow_up: None,
        ..QueuedMessage::default()
    });
    let (recovered, _, _) = interrupt_recovered(&crashed, Some(message), HashMap::new(), true);
    assert_eq!(recovered.status, SessionStatus::Idle);
    assert_eq!(recovered.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(
        recovered
            .session
            .queued_messages
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["followup"]
    );
    assert!(notices(&recovered).is_empty());
    assert_eq!(user(&recovered).turn.as_ref().unwrap().run_id, run_id);
    assert_eq!(
        user(&recovered).turn.as_ref().unwrap().state,
        minicode_protocol::sessions::TurnState::Stopped
    );
    assert!(!can_auto_continue(&recovered, 2_000));
}

#[test]
fn recovery_requeues_note_envelopes_once_in_transcript_order() {
    let (current, _) = running("s1");
    let mut crashed = current.value;
    let mut envelopes: HashMap<String, QueuedMessage> = HashMap::new();
    for (id, dispatched) in [("z-first", false), ("a-second", false), ("sent", true)] {
        let note = minicode_protocol::sessions::NoteComposerCard {
            id: id.into(),
            slug: id.into(),
            title: "Note".into(),
            source_cwd: Some("/repo".into()),
            body: format!("immutable body {id}"),
        };
        crashed.session.blocks.push(Arc::new(Block::User(UserBlock {
            id: id.into(),
            text: format!("message {id}"),
            note_card: Some(note.card()),
            dispatched_at: dispatched.then_some(1_001),
            ..Default::default()
        })));
        envelopes.insert(
            id.into(),
            QueuedMessage {
                id: id.into(),
                text: format!("message {id}"),
                attachments: Vec::new(),
                note_card: Some(note),
                ci_context: Some("CI evidence".into()),
                follow_up: None,
                ..QueuedMessage::default()
            },
        );
    }
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO projects(id,cwd,name) VALUES ('p1','/repo','repo')",
        [],
    )
    .unwrap();
    let tx = conn.transaction().unwrap();
    SessionStore::save(
        &tx,
        &crashed,
        None,
        &fields_changed(),
        &SaveEvent::Changed,
        None,
    )
    .unwrap();
    for message in envelopes.values() {
        SessionStore::save_steer_envelope(&tx, "s1", message).unwrap();
    }
    tx.commit().unwrap();
    let persisted = SessionStore::find(&conn, "s1").unwrap().unwrap();
    let envelopes = SessionStore::steer_envelopes(&conn, "s1").unwrap();
    let (recovered, _, _) = interrupt_recovered(&persisted, None, envelopes, false);
    let queued = &recovered.session.queued_messages;
    assert_eq!(
        queued.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["z-first", "a-second"]
    );
    assert_eq!(
        queued[0].note_card.as_ref().unwrap().body,
        "immutable body z-first"
    );
    assert_eq!(queued[1].ci_context.as_deref(), Some("CI evidence"));
    assert!(recovered.session.blocks.iter().any(|b| b.id() == "sent"));
    assert!(!recovered.session.blocks.iter().any(|b| b.id() == "z-first"));
}

#[test]
fn queue_and_switching_steer_preserve_ci_evidence() {
    let (current, _) = running("s1");
    let mut switching = current.clone();
    switching.value.session.harness = codex::ID;
    for (method, session) in [
        (minicode_protocol::sessions::SessionsQueue::NAME, current),
        (minicode_protocol::sessions::SessionsSteer::NAME, switching),
    ] {
        let admitted = admit_json(
            &state(vec![session]),
            method,
            "evidence",
            json!({"sessionId":"s1", "text":"Keep text", "presentation":{"ciContext":"build log"}}),
            2_000,
        )
        .unwrap();
        let message = &admitted.next.session.queued_messages[0];
        assert_eq!(message.text, "Keep text");
        assert_eq!(message.ci_context.as_deref(), Some("build log"));
    }
}

#[test]
fn recovery_ends_every_call_the_interrupted_turn_left_open() {
    let (current, run) = running("s1");
    let mut core = state(vec![current]);
    on_signal(
        &mut core,
        "s1",
        &run,
        &tool_started("call_sleep", "sleep 30", "in_progress", false),
        2,
    );
    on_signal(
        &mut core,
        "s1",
        &run,
        &tool_started("call_bg", "npm run dev", "in_progress", true),
        3,
    );
    let (recovered, _, _) =
        interrupt_recovered(&core.sessions["s1"].value, None, HashMap::new(), false);
    for call in ["call_sleep", "call_bg"] {
        assert_eq!(
            tool_row(&recovered, call).status.as_deref(),
            Some("cancelled")
        );
    }
}

#[test]
fn a_conversation_another_live_session_holds_is_refused() {
    let harnesses = [claude::ID, codex::ID, opencode::ID, pi::ID, antigravity::ID];
    let held = |id: &str, harness: HarnessId, live: bool| {
        let mut value = value(id, Vec::new());
        value.session.harness = harness;
        value.session.provider_session_id = Some("shared".to_owned());
        let mut state = SessionState::saved(value);
        state.live = live;
        state
    };
    let send_b = |sessions: Vec<SessionState>| {
        let mut core = state(sessions);
        for harness in harnesses {
            core.harnesses
                .insert(harness, descriptor(harness, every_capability()));
        }
        admit_json(
            &core,
            SessionsSend::NAME,
            "u1",
            json!({ "sessionId": "b", "text": "Go" }),
            1,
        )
    };
    for harness in harnesses {
        let refused = error_of(send_b(vec![
            held("a", harness, true),
            held("b", harness, false),
        ]));
        assert_eq!(
            (refused.code, refused.reason.as_deref()),
            (ErrorCode::Conflict, Some("resume_in_use")),
            "{harness:?}"
        );
        send_b(vec![held("a", harness, false), held("b", harness, false)]).unwrap();
        send_b(vec![held("a", harness, true), held("b", harness, true)]).unwrap();
        for other in harnesses.into_iter().filter(|other| *other != harness) {
            send_b(vec![held("a", other, true), held("b", harness, false)]).unwrap();
        }
    }
}

#[test]
fn recovery_interrupts_and_only_a_resumable_notice_continues() {
    let started = Block::User(UserBlock {
        id: "turn".to_owned(),
        text: "Work".to_owned(),
        attachments: Vec::new(),
        started_at: Some(8_000),
        turn: Some(minicode_transcript::turns::running_turn("old-run")),
        duration_ms: None,
        turn_model: None,
        provider_turn_id: None,
        turn_metrics: None,
        ..UserBlock::default()
    });
    let mut crashed = value("s1", vec![started]);
    crashed.status = SessionStatus::Running;
    crashed.run_id = Some("old-run".to_owned());
    crashed.updated_at = 10_000;
    crashed.session.busy = true;
    const NOW: i64 = 10_000;
    let (recovered, changed, _) = interrupt_recovered(&crashed, None, HashMap::new(), false);
    assert_eq!(recovered.status, SessionStatus::Interrupted);
    assert!(!recovered.session.busy);
    assert_eq!(user(&recovered).duration_ms, Some(2_000));
    assert_eq!(
        notices(&recovered),
        vec![(
            BACKEND_INTERRUPT_MESSAGE.to_owned(),
            Some(NoticeKind::Interrupt)
        )]
    );
    assert!(changed.ids.contains(&"turn".to_owned()));
    assert!(!can_auto_continue(&recovered, NOW));

    let mut resumable = recovered;
    resumable.session.provider_session_id = Some("conversation".to_owned());
    assert!(can_auto_continue(&resumable, NOW));
    let mut archived = resumable.clone();
    archived.archived = true;
    assert!(!can_auto_continue(&archived, NOW));
    let mut home = resumable.clone();
    home.session.cwd = "~".to_owned();
    assert!(!can_auto_continue(&home, NOW));
    let mut answered = resumable;
    let reply = Block::Assistant(AssistantBlock {
        id: "a".to_owned(),
        text: "Done".to_owned(),
        streaming: false,
    });
    answered.session.blocks.push(Arc::new(reply));
    assert!(!can_auto_continue(&answered, NOW));
}

#[test]
fn continue_ids_are_the_hash_of_the_session_and_notice() {
    assert_eq!(
        continue_command_id("s1", "n1"),
        "cac9625fe916ece714fbc3e8ab434632b02527e8dbfc72f49f7b7fe7fa3b573a"
    );
    assert_ne!(
        continue_command_id("s1", "n1"),
        continue_command_id("s1", "n2")
    );
}
