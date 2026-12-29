use super::*;

fn handed_to_codex(raw_commands: bool) -> CoreState {
    let sent = Block::User(UserBlock {
        id: "u1".into(),
        text: "Fix the bug".into(),
        turn: Some(LatestTurn {
            run_id: "r1".into(),
            state: TurnState::Settled,
            error: None,
            dispatched_at: Some(1),
            accepted_at: Some(2),
            ..LatestTurn::default()
        }),
        turn_model: Some(TurnModel {
            harness: claude::ID,
            id: "claude:opus".into(),
            name: "Opus".into(),
        }),
        ..UserBlock::default()
    });
    let reply = Block::Assistant(AssistantBlock {
        id: "a1".into(),
        text: "Fixed".into(),
        streaming: false,
    });
    let mut session = value("s1", vec![sent, reply]);
    session.session.harness = codex::ID;
    session.session.model = "codex:gpt-5".into();
    session.session.handoff = Some(SessionHandoff {
        from: claude::ID,
        model: "claude:opus".into(),
        conversation: Some("c-1".into()),
        transcript: None,
        reason: HandoffReason::Switch,
    });
    let mut core = state(vec![SessionState::saved(session)]);
    let capabilities = Capabilities {
        raw_slash_commands: raw_commands,
        ..every_capability()
    };
    core.harnesses
        .insert(codex::ID, descriptor(codex::ID, capabilities));
    core
}

fn submitted(outcome: &AdmitOutcome) -> &TurnInput {
    outcome
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Submit(input) => Some(input),
            _ => None,
        })
        .expect("a submit")
}

#[test]
fn the_first_turn_on_the_new_harness_carries_the_handoff_once() {
    let core = handed_to_codex(false);
    let instructions = app_instructions(
        &core.sessions["s1"].value.session,
        core.sessions["s1"].value.app,
        None,
    );
    let first = send(&core, "s1", "next", "Go on", 3_000);
    let input = submitted(&first);
    assert!(
        input.text.starts_with(
            "<minicode kind=\"handoff\" from=\"claude\" model=\"claude:opus\" \
             conversation=\"c-1\" omitted=\"0\">"
        ),
        "{}",
        input.text
    );
    assert!(
        input
            .text
            .contains("[user]\nFix the bug\n\n[assistant · settled]\nFixed")
    );
    assert!(
        input.text.ends_with("</minicode>\n\nGo on"),
        "{}",
        input.text
    );
    assert_eq!(input.instructions.as_deref(), Some(instructions.as_str()));
    let user = last_user_block(&first.next);
    assert_eq!(user.text, "Go on");
    assert_eq!(
        user.handoff,
        Some(TurnHandoff {
            from: claude::ID,
            model: "claude:opus".into(),
            messages: 2,
            omitted: 0,
            reason: HandoffReason::Switch,
        })
    );
    assert!(first.next.session.handoff.is_some());
    let run = first.next.run_id.clone().unwrap();
    let mut core = core;
    core.sessions
        .insert("s1".into(), SessionState::saved(first.next));
    assert!(!hand_over(&mut core, "s1", "another-run"));
    assert!(core.sessions["s1"].value.session.handoff.is_some());
    assert!(hand_over(&mut core, "s1", &run));
    assert_eq!(core.sessions["s1"].value.session.handoff, None);

    let mut idle = core.sessions["s1"].clone();
    idle.value.status = SessionStatus::Idle;
    idle.value.session.busy = false;
    let mut core = state(vec![idle]);
    core.harnesses
        .insert(codex::ID, descriptor(codex::ID, every_capability()));
    let second = send(&core, "s1", "after", "Then this", 4_000);
    assert_eq!(submitted(&second).text, "Then this");
    assert_eq!(last_user_block(&second.next).handoff, None);
}

#[test]
fn a_native_command_or_a_compaction_leaves_the_handoff_pending() {
    let core = handed_to_codex(true);
    let command = send(&core, "s1", "cmd", "/status", 3_000);
    assert_eq!(submitted(&command).text, "/status");
    assert_eq!(last_user_block(&command.next).handoff, None);
    assert!(command.next.session.handoff.is_some());
    let compact = admit_json(
        &core,
        SessionsCompact::NAME,
        "compact",
        json!({ "sessionId": "s1" }),
        3_000,
    )
    .unwrap();
    assert!(compact.next.session.handoff.is_some());
    assert_eq!(last_user_block(&compact.next).handoff, None);

    let mut empty = handed_to_codex(false);
    let session = &mut empty.sessions.get_mut("s1").unwrap().value.session;
    session.blocks.clear();
    let sent = send(&empty, "s1", "next", "Hello", 3_000);
    assert_eq!(submitted(&sent).text, "Hello");
    assert_eq!(sent.next.session.handoff, None);
}
