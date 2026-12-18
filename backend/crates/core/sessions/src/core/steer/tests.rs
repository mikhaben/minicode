use minicode_integrations::{claude, codex};
use serde_json::{Value, json};

use super::*;
use crate::core::fixtures::{
    admit_as, ctx, descriptor, every_capability, refused, running, state, value,
};
use crate::core::queue::QueueHold;
use crate::decide::{AdmitOutcome, Run, SessionState};
use minicode_kernel::ClientId;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::Method;
use minicode_protocol::sessions::{NoteCard, NoteComposerCard, QueueStatus};
use minicode_protocol::sessions::{
    SessionsQueueForceSteer, SessionsQueueMove, SessionsQueueSteer, SessionsSend, SessionsSteer,
};

fn steered(outcome: &AdmitOutcome) -> &SteerInput {
    outcome
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Steer(request) => Some(&request.input),
            _ => None,
        })
        .expect("a steer")
}

fn last_user(value: &HostSession) -> UserBlock {
    match &**value.session.blocks.last().expect("a block") {
        Block::User(user) => user.clone(),
        other => panic!("the last block is {other:?}"),
    }
}

fn note() -> Value {
    json!({ "id": "n1", "slug": "overview", "title": "Overview", "body": "Ship it." })
}

#[test]
fn a_steer_shows_its_message_at_once_and_hands_the_harness_its_prompt() {
    let (current, _) = running("s1");
    let core = state(vec![current]);
    let ci = "CI failed on test_auth";
    let outcome = admit_as(
        &core,
        SessionsSteer::NAME,
        &ctx("steer-1", None),
        json!({ "text": "hi", "presentation": { "noteCard": note(), "ciContext": ci } }),
    )
    .unwrap();
    let user = last_user(&outcome.next);
    assert_eq!((user.id.as_str(), user.text.as_str()), ("steer-1", "hi"));
    assert_eq!(
        user.note_card,
        Some(NoteCard {
            id: "n1".into(),
            slug: "overview".into(),
            title: "Overview".into(),
            source_cwd: None,
        })
    );
    assert_eq!(user.ci_context.as_deref(), Some(ci));
    assert_eq!((user.started_at, user.turn_model), (None, None));
    let input = steered(&outcome);
    assert_eq!(
        input.text,
        "hi\n\n---\nReferenced note \"Overview\":\n\nShip it."
    );
    assert_eq!(outcome.changed.ids, ["steer-1"]);
    assert_eq!(outcome.next.status, SessionStatus::Running);
    assert!(outcome.checks_reservation);
    let plain = admit_as(
        &core,
        SessionsSteer::NAME,
        &ctx("steer-2", None),
        json!({ "text": " more " }),
    )
    .unwrap();
    assert_eq!(steered(&plain).text, "more");
    assert_eq!(last_user(&plain.next).text, " more ");
}

#[test]
fn legacy_fallback_keeps_the_explicit_block_and_envelope_identity_separate_from_its_drain_receipt()
{
    let (current, _) = running("s1");
    let core = state(vec![current]);
    let mut context = ctx("drain-receipt", None);
    context.steer_block_id = Some("explicit-steer".into());
    let outcome = admit_as(
        &core,
        SessionsSteer::NAME,
        &context,
        json!({"text":"Keep me","presentation":{"ciContext":"source attribution"}}),
    )
    .unwrap();
    assert_eq!(outcome.receipt.command_id, "drain-receipt");
    assert_eq!(last_user(&outcome.next).id, "explicit-steer");
    assert_eq!(
        last_user(&outcome.next).ci_context.as_deref(),
        Some("source attribution")
    );
    let request = outcome
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Steer(request) => Some(request),
            _ => None,
        })
        .unwrap();
    assert_eq!(request.message.id, "explicit-steer");
    assert_eq!(
        request.message.ci_context.as_deref(),
        Some("source attribution")
    );
    assert_eq!(outcome.changed.ids, ["explicit-steer"]);
}

#[test]
fn a_steer_needs_a_running_turn_that_takes_it() {
    let (current, _) = running("s1");
    let core = state(vec![current]);
    let mut unable = core.clone();
    unable
        .harnesses
        .get_mut(&claude::ID)
        .unwrap()
        .capabilities
        .steer = false;
    let steer = |core: &CoreState, ctx: &CommandContext, text: &str| {
        admit_as(core, SessionsSteer::NAME, ctx, json!({ "text": text }))
    };
    assert_eq!(
        refused(steer(&unable, &ctx("a", None), "More")),
        (ErrorCode::Unsupported, Some("steer_unsupported".to_owned()))
    );
    let idle = state(vec![SessionState::saved(value("s1", Vec::new()))]);
    assert_eq!(
        refused(steer(&idle, &ctx("b", None), "More")),
        (ErrorCode::Conflict, Some("not_running".to_owned()))
    );
    assert_eq!(
        refused(steer(&core, &ctx("u1", None), "More")),
        (ErrorCode::Conflict, Some("block_id_in_use".to_owned()))
    );
}

#[test]
fn a_queued_message_leaves_the_queue_in_the_steer_that_sends_it() {
    let (mut current, _) = running("s1");
    let card: NoteComposerCard = serde_json::from_value(note()).unwrap();
    current.value.session.queued_messages = vec![
        QueuedMessage {
            id: "q1".into(),
            text: "Correct this".into(),
            attachments: Vec::new(),
            note_card: Some(card),
            ci_context: None,
            follow_up: None,
            ..QueuedMessage::default()
        },
        QueuedMessage {
            id: "q2".into(),
            text: "Later".into(),
            attachments: Vec::new(),
            note_card: None,
            ci_context: None,
            follow_up: None,
            ..QueuedMessage::default()
        },
    ];
    current.value.session.queue_status = Some(QueueStatus::Active);
    current.value.session.editing_queued_message_id = Some("q1".into());
    let mut core = state(vec![current]);
    core.holds.insert(
        "s1".into(),
        QueueHold {
            client_id: ClientId("desk-a".into()),
            queue_id: "q1".into(),
        },
    );
    let steer = |core: &CoreState, client: Option<&str>, queue: &str| {
        admit_as(
            core,
            SessionsQueueSteer::NAME,
            &ctx("promote", client),
            json!({ "queueId": queue }),
        )
    };
    assert_eq!(
        refused(steer(&core, None, "missing")).0,
        ErrorCode::NotFound
    );
    assert_eq!(
        refused(steer(&core, Some("desk-b"), "q1")),
        (ErrorCode::Forbidden, Some("queue_held".to_owned()))
    );
    let promoted = steer(&core, Some("desk-a"), "q1").unwrap();
    let session = &promoted.next.session;
    assert_eq!(session.queued_messages.len(), 1);
    assert_eq!(session.queued_messages[0].id, "q2");
    assert_eq!(session.editing_queued_message_id, None);
    let user = last_user(&promoted.next);
    assert_eq!(
        (user.id.as_str(), user.text.as_str()),
        ("promote", "Correct this")
    );
    assert!(user.note_card.is_some());
    assert!(steered(&promoted).text.ends_with("Ship it."));
    assert_eq!(promoted.effects.last(), Some(&Effect::Hold(None)));
    let other = steer(&core, Some("desk-b"), "q2").unwrap();
    assert!(!other.effects.contains(&Effect::Hold(None)));
    core.safe_inputs.insert(claude::ID);
    let safe = steer(&core, Some("desk-b"), "q2").unwrap();
    assert_eq!(
        safe.next
            .session
            .queued_messages
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["q2", "q1"]
    );
    assert_eq!(
        safe.next.session.editing_queued_message_id.as_deref(),
        Some("q1")
    );
    assert!(!safe.effects.contains(&Effect::Hold(None)));
    let own = steer(&core, Some("desk-a"), "q1").unwrap();
    assert_eq!(own.next.session.editing_queued_message_id, None);
    assert!(own.effects.contains(&Effect::Hold(None)));
}

#[test]
fn a_steer_during_manual_compaction_waits_outside_the_transcript() {
    let (mut current, _) = running("s1");
    let Block::User(user) = Arc::make_mut(&mut current.value.session.blocks[0]) else {
        panic!("the running turn has a user block")
    };
    user.text = "/compact".into();
    user.compaction = Some(minicode_protocol::sessions::Compaction {
        origin: minicode_protocol::sessions::CompactionOrigin::User,
    });
    let original = current.value.session.blocks.clone();
    let core = state(vec![current]);
    for undo_ms in [None, Some(3000)] {
        let mut params = json!({"text":"Reconnected follow-up","followUp":"queue"});
        if let Some(undo_ms) = undo_ms {
            params["undoMs"] = json!(undo_ms);
        }
        let sent = admit_as(&core, SessionsSend::NAME, &ctx("replayed", None), params).unwrap();
        assert_eq!(sent.next.session.blocks, original);
        if undo_ms.is_some() {
            let held = &sent.next.session.sending[0];
            assert_eq!(held.id, "replayed");
            assert_eq!(
                held.follow_up,
                Some(minicode_protocol::settings::FollowUpBehavior::Queue)
            );
            assert!(sent.next.session.queued_messages.is_empty());
        } else {
            let queued = &sent.next.session.queued_messages[0];
            assert_eq!(queued.id, "replayed");
            assert_eq!(queued.text, "Reconnected follow-up");
        }
    }
    let outcome = admit_as(
        &core,
        SessionsSteer::NAME,
        &ctx("follow-up", None),
        json!({"text":"After compaction"}),
    )
    .unwrap();
    assert_eq!(outcome.next.session.blocks, original);
    assert_eq!(
        outcome.next.session.queued_messages[0].text,
        "After compaction"
    );
    assert!(
        !outcome
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::SafeInput { .. } | Effect::Steer(_)))
    );
    let mut saved = SessionState::saved(outcome.next.clone());
    saved.run = core.sessions["s1"].run.clone();
    saved
        .value
        .session
        .queued_messages
        .push(queued_message("select"));
    let original = saved.value.session.queued_messages[1].clone();
    let promoted = admit_as(
        &state(vec![saved]),
        SessionsQueueSteer::NAME,
        &ctx("promote", None),
        json!({"queueId":"select"}),
    )
    .unwrap();
    assert_eq!(promoted.next.session.queued_messages[0], original);
    assert!(
        !promoted
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::SafeInput { .. } | Effect::Steer(_)))
    );
    let mut forcing = SessionState::saved(promoted.next);
    forcing.run = core.sessions["s1"].run.clone();
    let run = forcing.run.as_mut().unwrap();
    (run.cancelled, run.forced) = (true, true);
    let forced = state(vec![forcing]);
    for params in [
        json!({"queueId":"follow-up","beforeQueueId":"select"}),
        json!({"queueId":"select"}),
    ] {
        let moved = admit_as(
            &forced,
            SessionsQueueMove::NAME,
            &ctx("move", Some("phone")),
            params,
        );
        assert_eq!(refused(moved).0, ErrorCode::Conflict);
    }
    let later = admit_as(
        &forced,
        SessionsSteer::NAME,
        &ctx("later", None),
        json!({"text":"After the forced follow-up"}),
    )
    .unwrap();
    assert_eq!(later.next.session.queued_messages[0].id, "select");
    let promoted_later = admit_as(
        &forced,
        SessionsQueueSteer::NAME,
        &ctx("promote-later", None),
        json!({"queueId":"follow-up"}),
    )
    .unwrap();
    assert_eq!(promoted_later.next.session.queued_messages[0].id, "select");
    let forced_again = admit_as(
        &forced,
        SessionsQueueForceSteer::NAME,
        &ctx("force-later", None),
        json!({"queueId":"follow-up"}),
    )
    .unwrap();
    assert_eq!(forced_again.next.session.queued_messages[0].id, "select");
    assert_eq!(forced_again.effects, [Effect::Publish]);
}

#[test]
fn a_move_cannot_cross_an_edit_held_on_another_device() {
    let (mut current, _) = running("s1");
    current.value.session.queued_messages = ["a", "b", "c"].map(queued_message).to_vec();
    let mut core = state(vec![current]);
    core.holds.insert(
        "s1".into(),
        QueueHold {
            client_id: ClientId("desktop".into()),
            queue_id: "b".into(),
        },
    );
    for params in [
        json!({"queueId":"c","beforeQueueId":"a"}),
        json!({"queueId":"a"}),
    ] {
        let moved = admit_as(
            &core,
            SessionsQueueMove::NAME,
            &ctx("move", Some("phone")),
            params,
        );
        assert_eq!(refused(moved).1.as_deref(), Some("queue_held"));
    }
}

#[test]
fn native_safe_steers_wait_behind_idle_maintenance() {
    for (retained, disabled) in [(false, false), (true, false), (false, true)] {
        let (mut current, _) = running("s1");
        let Block::User(user) = Arc::make_mut(&mut current.value.session.blocks[0]) else {
            panic!("the running turn has a user block")
        };
        user.id = "idle-compact:episode".into();
        user.text = "/compact".into();
        let mut core = state(vec![current]);
        if retained {
            core.retained_steers.insert(claude::ID);
        } else {
            core.safe_inputs.insert(claude::ID);
        }
        if disabled {
            core.native_safe_disabled.insert("s1".into());
        }
        let mut context = ctx("drain-receipt", None);
        context.steer_block_id = Some("real-work".into());
        let outcome = admit_as(
            &core,
            SessionsSteer::NAME,
            &context,
            json!({"text":"Owner wins"}),
        )
        .unwrap();
        assert!(
            !outcome
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::SafeInput { .. } | Effect::Steer(_)))
        );
        assert_eq!(outcome.receipt.command_id, "drain-receipt");
        assert_eq!(outcome.next.session.queued_messages[0].id, "real-work");
        assert_eq!(outcome.next.session.queued_messages[0].follow_up, None);
        let mut saved = SessionState::saved(outcome.next.clone());
        saved.run = core.sessions["s1"].run.clone();
        core.sessions.insert("s1".into(), saved);
        let promoted = admit_as(
            &core,
            SessionsQueueSteer::NAME,
            &ctx("promote", None),
            json!({"queueId":"real-work"}),
        )
        .unwrap();
        assert!(
            !promoted
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::SafeInput { .. } | Effect::Steer(_)))
        );
        assert_eq!(promoted.next.session.queued_messages.len(), 1);
        assert_eq!(promoted.next.session.queued_messages[0].text, "Owner wins");
    }
}

#[test]
fn a_steer_during_a_switched_turn_waits_first_in_the_queue() {
    let (mut current, _) = running("s1");
    current.value.session.harness = codex::ID;
    current.value.session.queued_messages = vec![QueuedMessage {
        id: "q1".into(),
        text: "Later".into(),
        attachments: Vec::new(),
        note_card: None,
        ci_context: None,
        follow_up: None,
        ..QueuedMessage::default()
    }];
    let mut core = state(vec![current]);
    core.harnesses
        .insert(codex::ID, descriptor(codex::ID, every_capability()));
    let outcome = admit_as(
        &core,
        SessionsSteer::NAME,
        &ctx("now", None),
        json!({ "text": "Go on" }),
    )
    .unwrap();
    assert_eq!(outcome.effects, [Effect::Publish]);
    let queued: Vec<&str> = outcome
        .next
        .session
        .queued_messages
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    assert_eq!(queued, ["now", "q1"]);
    assert_eq!(outcome.next.status, SessionStatus::Running);
    assert_eq!(last_user(&outcome.next).id, "u1");
}

fn queued_message(id: &str) -> QueuedMessage {
    QueuedMessage {
        id: id.into(),
        text: id.into(),
        attachments: Vec::new(),
        note_card: None,
        ci_context: None,
        follow_up: Some(minicode_protocol::settings::FollowUpBehavior::Steer),
        ..QueuedMessage::default()
    }
}

#[test]
fn force_steer_puts_the_message_first_and_stops_the_turn_once() {
    let (mut current, _) = running("s1");
    current.value.session.queued_messages = vec![queued_message("q1"), queued_message("q2")];
    current.value.session.queue_status = Some(QueueStatus::Active);
    let mut core = state(vec![current]);
    core.safe_inputs.insert(claude::ID);
    let force = |core: &CoreState, client: Option<&str>, queue: &str| {
        admit_as(
            core,
            SessionsQueueForceSteer::NAME,
            &ctx("force", client),
            json!({ "queueId": queue }),
        )
    };
    assert_eq!(
        refused(force(&core, None, "missing")).0,
        ErrorCode::NotFound
    );
    core.holds.insert(
        "s1".into(),
        QueueHold {
            client_id: ClientId("desk-a".into()),
            queue_id: "q2".into(),
        },
    );
    assert_eq!(
        refused(force(&core, Some("desk-b"), "q2")),
        (ErrorCode::Forbidden, Some("queue_held".to_owned()))
    );
    let forced = force(&core, Some("desk-a"), "q2").unwrap();
    let order: Vec<&str> = forced
        .next
        .session
        .queued_messages
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    assert_eq!(order, ["q2", "q1"]);
    assert_eq!(
        forced.effects,
        [
            Effect::Publish,
            Effect::Hold(None),
            Effect::Interrupt,
            Effect::Forced
        ]
    );
    assert_eq!(forced.next.status, SessionStatus::Running);

    let mut again = core.clone();
    let stopping = again.sessions.get_mut("s1").unwrap();
    stopping.value.session.queued_messages = vec![queued_message("q2"), queued_message("q1")];
    let run = stopping.run.as_mut().unwrap();
    (run.cancelled, run.forced) = (true, true);
    again.holds.clear();
    let repeat = force(&again, None, "q2").unwrap();
    assert_eq!(repeat.effects, [Effect::Publish]);

    let mut idle = state(vec![SessionState::saved(value("s1", Vec::new()))]);
    let session = &mut idle.sessions.get_mut("s1").unwrap().value.session;
    session.queued_messages = vec![queued_message("q1"), queued_message("q2")];
    session.queue_status = Some(QueueStatus::Paused);
    let sent = force(&idle, None, "q2").unwrap();
    assert_eq!(sent.next.session.queued_messages[0].id, "q2");
    assert_eq!(sent.next.session.queue_status, Some(QueueStatus::Active));
    assert_eq!(sent.effects, [Effect::Publish, Effect::Drain]);
}

#[test]
fn a_forced_stop_settles_into_the_next_turn() {
    let (mut current, _) = running("s1");
    current.value.session.queued_messages = vec![queued_message("q2")];
    current.value.session.queue_status = Some(QueueStatus::Active);
    let settle = |forced: bool| {
        let mut stopped = current.clone();
        let run = stopped.run.as_mut().unwrap();
        (run.cancelled, run.forced) = (true, forced);
        decide::settle(
            &state(vec![stopped]),
            "s1",
            &minicode_harness::api::TurnOutcome::Cancelled,
            9_000,
        )
    };
    let forced = settle(true);
    assert_eq!(forced.effects.last(), Some(&Effect::Drain));
    assert_eq!(
        forced.next.unwrap().value.session.queue_status,
        Some(QueueStatus::Active)
    );
    let user = settle(false);
    assert_ne!(user.effects.last(), Some(&Effect::Drain));
    assert_eq!(
        user.next.unwrap().value.session.queue_status,
        Some(QueueStatus::Paused)
    );
}

fn request(outcome: &AdmitOutcome) -> SteerRequest {
    outcome
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Steer(request) => Some((**request).clone()),
            _ => None,
        })
        .expect("a steer")
}

#[test]
fn a_steer_never_received_goes_first_in_the_queue_when_its_turn_settles() {
    let (current, run) = running("s1");
    let core = state(vec![current]);
    let ci = "CI failed";
    let steered = admit_as(
        &core,
        SessionsSteer::NAME,
        &ctx("steer-1", None),
        json!({ "text": "hi", "presentation": { "noteCard": note(), "ciContext": ci } }),
    )
    .unwrap();
    let message = request(&steered).message;
    assert_eq!(
        (message.id.as_str(), message.text.as_str()),
        ("steer-1", "hi")
    );
    assert_eq!(
        message.note_card.as_ref().map(|card| card.body.as_str()),
        Some("Ship it.")
    );
    assert_eq!(message.ci_context.as_deref(), Some(ci));

    let mut sent = SessionState::saved(steered.next);
    sent.run = Some(Run::new(run));
    sent.value.session.queued_messages = vec![QueuedMessage {
        id: "later".into(),
        text: "Later".into(),
        attachments: Vec::new(),
        note_card: None,
        ci_context: None,
        follow_up: None,
        ..QueuedMessage::default()
    }];
    let changed = requeue(&mut sent.value.session, vec![message.clone()]);
    assert!(changed.fields);
    let ids: Vec<&str> = sent
        .value
        .session
        .queued_messages
        .iter()
        .map(|queued| queued.id.as_str())
        .collect();
    assert_eq!(ids, ["steer-1", "later"]);
    assert!(
        !sent
            .value
            .session
            .blocks
            .iter()
            .any(|block| block.id() == "steer-1")
    );
    assert_eq!(sent.value.session.queue_status, Some(QueueStatus::Active));

    let settle = |stopped: bool| {
        let mut current = sent.clone();
        current.run.as_mut().unwrap().cancelled = stopped;
        let core = state(vec![current]);
        decide::settle(
            &core,
            "s1",
            &minicode_harness::api::TurnOutcome::Completed,
            9_000,
        )
    };
    let clean = settle(false);
    assert_eq!(clean.effects.last(), Some(&Effect::Drain));
    let stopped = settle(true);
    assert_ne!(stopped.effects.last(), Some(&Effect::Drain));
    assert_eq!(
        stopped.next.unwrap().value.session.queue_status,
        Some(QueueStatus::Paused)
    );

    let mut idle = SessionState::saved(sent.value.clone());
    idle.value.session.queued_messages.clear();
    let decision = requeued(&state(vec![idle]), "s1", message);
    let next = decision.next.unwrap();
    assert_eq!(next.value.session.queued_messages[0].id, "steer-1");
    assert!(matches!(
        decision.effects.as_slice(),
        [Effect::PersistRequeued { anchor }, Effect::Publish] if anchor == "steer-1"
    ));
}
