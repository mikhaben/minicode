use minicode_integrations::codex;
use serde_json::json;

use super::*;
use crate::core::fixtures::{admit_as, ctx, refused, running, state, user_block, value};
use crate::decide::{Run, admit, interrupt_recovered, settle};
use minicode_harness::api::TurnOutcome;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::sessions::{Actor, Block, TurnModel, UsageLimit, Wake, WakeReason};
use minicode_protocol::sessions::{
    SessionsQueue, SessionsQueueHold, SessionsQueueRelease, SessionsQueueRemove,
    SessionsQueueResume, SessionsQueueUpdate,
};
use serde_json::Value;

fn message(id: &str, text: &str) -> QueuedMessage {
    QueuedMessage {
        id: id.to_owned(),
        text: text.to_owned(),
        attachments: Vec::new(),
        ..QueuedMessage::default()
    }
}

fn queued() -> HostSession {
    let mut value = value("s1", vec![user_block("u0", "Earlier")]);
    value.session.queued_messages = vec![message("a", "first"), message("b", "second")];
    value.session.queue_status = Some(QueueStatus::Active);
    value
}

fn ids(value: &HostSession) -> Vec<&str> {
    value
        .session
        .queued_messages
        .iter()
        .map(|message| message.id.as_str())
        .collect()
}

fn held_by(core: &mut CoreState, client: &str, queue_id: &str) {
    let hold = QueueHold {
        client_id: ClientId(client.to_owned()),
        queue_id: queue_id.to_owned(),
    };
    core.holds.insert("s1".to_owned(), hold);
}

fn open() -> DrainContext {
    DrainContext {
        closing: false,
        update_reserved: false,
        retiring: false,
        switching_turn: false,
        can_steer: true,
        native_off: false,
        follow_up: FollowUpBehavior::Steer,
        held_queue_id: None,
    }
}

fn busy() -> HostSession {
    let mut value = queued();
    value.status = SessionStatus::Running;
    value.session.busy = true;
    value
}

#[test]
fn drain_decision_follows_every_guard() {
    let send_a = DrainAction::Send(message("a", "first"));
    let steer_a = DrainAction::Steer(message("a", "first"));
    let with = |edit: fn(&mut HostSession)| {
        let mut value = queued();
        edit(&mut value);
        value
    };
    let busy_with = |edit: fn(&mut HostSession)| {
        let mut value = busy();
        edit(&mut value);
        value
    };
    let ctx_with = |edit: fn(&mut DrainContext)| {
        let mut ctx = open();
        edit(&mut ctx);
        ctx
    };
    let cases: Vec<(&str, HostSession, DrainContext, DrainAction)> = vec![
        ("an idle session", queued(), open(), send_a.clone()),
        (
            "closing",
            queued(),
            ctx_with(|c| c.closing = true),
            DrainAction::Nothing,
        ),
        (
            "archived",
            with(|value| value.archived = true),
            open(),
            DrainAction::Nothing,
        ),
        (
            "an update reserved",
            queued(),
            ctx_with(|c| c.update_reserved = true),
            DrainAction::Nothing,
        ),
        (
            "retiring",
            queued(),
            ctx_with(|c| c.retiring = true),
            DrainAction::Nothing,
        ),
        (
            "paused",
            with(|v| v.session.queue_status = Some(QueueStatus::Paused)),
            open(),
            DrainAction::Nothing,
        ),
        (
            "resuming",
            with(|v| v.session.queue_status = Some(QueueStatus::Resuming)),
            open(),
            DrainAction::Nothing,
        ),
        (
            "a usage limit",
            with(|v| v.session.usage_limit = Some(UsageLimit::default())),
            open(),
            DrainAction::Nothing,
        ),
        (
            "the head held",
            queued(),
            ctx_with(|c| c.held_queue_id = Some("a".into())),
            DrainAction::Nothing,
        ),
        (
            "another message held",
            queued(),
            ctx_with(|c| c.held_queue_id = Some("b".into())),
            send_a.clone(),
        ),
        (
            "the head edited",
            with(|v| v.session.editing_queued_message_id = Some("a".into())),
            open(),
            DrainAction::Nothing,
        ),
        (
            "an empty queue",
            with(|v| v.session.queued_messages.clear()),
            open(),
            DrainAction::Nothing,
        ),
        (
            "a running turn that takes steers",
            busy(),
            open(),
            steer_a.clone(),
        ),
        (
            "a running turn, follow-ups queued",
            busy(),
            ctx_with(|c| c.follow_up = FollowUpBehavior::Queue),
            DrainAction::Nothing,
        ),
        (
            "a running turn, the head queued by its device",
            busy_with(|v| v.session.queued_messages[0].follow_up = Some(FollowUpBehavior::Queue)),
            open(),
            DrainAction::Nothing,
        ),
        (
            "a running turn, the head steered by its device",
            busy_with(|v| v.session.queued_messages[0].follow_up = Some(FollowUpBehavior::Steer)),
            ctx_with(|c| c.follow_up = FollowUpBehavior::Queue),
            DrainAction::Steer(QueuedMessage {
                follow_up: Some(FollowUpBehavior::Steer),
                ..message("a", "first")
            }),
        ),
        (
            "a running turn with background work, follow-ups queued",
            busy_with(|v| v.session.background_tasks = vec!["npm run dev".into()]),
            ctx_with(|c| c.follow_up = FollowUpBehavior::Queue),
            DrainAction::Nothing,
        ),
        (
            "a harness without steers",
            busy(),
            ctx_with(|c| c.can_steer = false),
            DrainAction::Nothing,
        ),
        (
            "a turn on the harness switched from",
            busy(),
            ctx_with(|c| c.switching_turn = true),
            DrainAction::Nothing,
        ),
        (
            "a paused queue beside a running turn",
            busy_with(|v| v.session.queue_status = Some(QueueStatus::Paused)),
            open(),
            DrainAction::Nothing,
        ),
    ];
    for (case, value, ctx, expected) in cases {
        assert_eq!(drain_decision(&value, &ctx), expected, "{case}");
    }
}

#[test]
fn drain_ids_are_the_hash_of_the_session_and_message() {
    assert_eq!(
        drain_command_id("s1", "q1").0,
        "3a09418e626fa0719de85a4cabbbf9d63c0e8cc44c96489d464b10751abcff65"
    );
    assert_ne!(drain_command_id("s1", "q1"), drain_command_id("s1", "q2"));
    assert_ne!(drain_command_id("s1", "q1"), drain_command_id("s2", "q1"));
}

#[test]
fn a_drained_message_keeps_the_actor_that_queued_it() {
    let mut value = queued();
    value.session.queued_messages[0].actor = Some(Box::new(Actor::automation("auto-1")));
    let core = state(vec![SessionState::saved(value)]);
    let action = drain_decision(&core.sessions["s1"].value, &open());
    let (command, ctx) = drain_command("s1", AppId::MINICODE, action)
        .unwrap()
        .unwrap();
    assert_eq!(ctx.queued_actor, Some(Actor::automation("auto-1")));
    let sent = admit(&core, &command, &ctx, 3_000).unwrap();
    let Block::User(user) = &**sent.next.session.blocks.last().unwrap() else {
        panic!("the drain adds a user block");
    };
    assert_eq!(user.actor.as_deref(), Some(&Actor::automation("auto-1")));
}

#[test]
fn drain_command_tracks_waking_actor_in_mixed_group_and_keeps_passive_only_unchanged() {
    let passive_peer = AgentMessage {
        version: 1,
        kind: minicode_protocol::sessions::AgentMessageKind::Message,
        coordination: Some(minicode_protocol::sessions::Coordination::Finding),
        policy: Some(minicode_protocol::sessions::DeliveryPolicy::Passive),
        from: "worker-a".into(),
        to: "worker-b".into(),
        delivery_id: Some("team:worker-a:f1".into()),
        request_id: Some("f1".into()),
        body: "Peer finding".into(),
        ..AgentMessage::default()
    };
    let parent_wake = AgentMessage {
        version: 1,
        kind: minicode_protocol::sessions::AgentMessageKind::Task,
        policy: Some(minicode_protocol::sessions::DeliveryPolicy::Wake),
        from: "parent".into(),
        to: "worker-b".into(),
        delivery_id: Some("coord:parent:w1".into()),
        request_id: Some("w1".into()),
        body: "Parent wake".into(),
        ..AgentMessage::default()
    };

    let mut mixed = queued();
    mixed.session.queued_messages[0].actor = Some(Box::new(Actor::agent("worker-a")));
    mixed.session.queued_messages[0].agent_messages =
        vec![passive_peer.clone(), parent_wake.clone()];
    let (_, ctx) = drain_command(
        "s1",
        AppId::MINICODE,
        DrainAction::Send(mixed.session.queued_messages[0].clone()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(ctx.queued_actor, Some(Actor::agent("parent")));
    assert_eq!(ctx.messages, vec![passive_peer.clone(), parent_wake]);

    let mut passive_only = queued();
    passive_only.session.queued_messages[0].actor = Some(Box::new(Actor::agent("worker-a")));
    passive_only.session.queued_messages[0].agent_messages = vec![passive_peer];
    let (_, passive_ctx) = drain_command(
        "s1",
        AppId::MINICODE,
        DrainAction::Send(passive_only.session.queued_messages[0].clone()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(passive_ctx.queued_actor, Some(Actor::agent("worker-a")));
}

#[test]
fn a_drain_sends_the_head_and_takes_it_out_of_the_queue_in_its_admission() {
    let core = state(vec![SessionState::saved(queued())]);
    let action = drain_decision(&core.sessions["s1"].value, &open());
    let (command, ctx) = drain_command("s1", AppId::MINICODE, action)
        .unwrap()
        .unwrap();
    assert_eq!(command.method(), SessionsSend::NAME);
    assert_eq!(ctx.command_id, drain_command_id("s1", "a"));
    assert_eq!(ctx.queued_message_id.as_deref(), Some("a"));
    assert!(ctx.user_origin);
    let sent = admit(&core, &command, &ctx, 3_000).unwrap();
    assert_eq!(ids(&sent.next), ["b"]);
    assert_eq!(sent.next.status, SessionStatus::Running);
    let user = sent.next.session.blocks.last().unwrap();
    assert_eq!(user.id(), ctx.command_id.0);
    assert!(matches!(&**user, Block::User(user) if user.text == "first"));
    assert!(sent.checks_reservation);

    let steer = drain_command(
        "s1",
        AppId::MINICODE,
        DrainAction::Steer(message("b", "second")),
    );
    let (command, ctx) = steer.unwrap().unwrap();
    assert_eq!(command.method(), SessionsSteer::NAME);
    assert_eq!(ctx.command_id, drain_command_id("s1", "b"));
    assert!(ctx.user_origin);
    assert!(drain_command("s1", AppId::MINICODE, DrainAction::Nothing).is_none());
}

#[test]
fn queue_edits_follow_the_queue_and_its_holds() {
    let core = state(vec![SessionState::saved(queued())]);
    let note = json!({ "id": "n", "slug": "n", "title": "N", "body": "B" });
    let added = admit_as(
        &core,
        SessionsQueue::NAME,
        &ctx("c", None),
        json!({ "text": "third", "presentation": { "noteCard": note } }),
    )
    .unwrap();
    assert_eq!(ids(&added.next), ["a", "b", "c"]);
    let third = &added.next.session.queued_messages[2];
    assert_eq!(
        third.note_card.as_ref().map(|card| card.body.as_str()),
        Some("B")
    );
    assert_eq!(added.effects, [Effect::Publish, Effect::Drain]);
    assert!(!added.checks_reservation);

    let mut fresh = value("s1", Vec::new());
    fresh.session.queue_status = None;
    let first = admit_as(
        &state(vec![SessionState::saved(fresh)]),
        SessionsQueue::NAME,
        &ctx("q", None),
        json!({ "text": "x" }),
    )
    .unwrap();
    assert_eq!(first.next.session.queue_status, Some(QueueStatus::Active));

    let updated = admit_as(
        &core,
        SessionsQueueUpdate::NAME,
        &ctx("u", None),
        json!({ "queueId": "b", "text": "Second, edited" }),
    )
    .unwrap();
    assert_eq!(
        updated.next.session.queued_messages[1].text,
        "Second, edited"
    );
    assert_eq!(updated.effects, [Effect::Publish, Effect::Drain]);
    let emptied = admit_as(
        &core,
        SessionsQueueUpdate::NAME,
        &ctx("e", None),
        json!({ "queueId": "b", "text": " " }),
    );
    assert_eq!(refused(emptied).0, ErrorCode::BadRequest);
    let missing = admit_as(
        &core,
        SessionsQueueRemove::NAME,
        &ctx("m", None),
        json!({ "queueId": "x" }),
    );
    assert_eq!(refused(missing).0, ErrorCode::NotFound);

    let mut edited = queued();
    edited.session.editing_queued_message_id = Some("b".into());
    let mut held = state(vec![SessionState::saved(edited)]);
    held_by(&mut held, "desk-a", "b");
    let theirs = admit_as(
        &held,
        SessionsQueueUpdate::NAME,
        &ctx("t", Some("desk-b")),
        json!({ "queueId": "b", "text": "mine" }),
    );
    assert_eq!(
        refused(theirs),
        (ErrorCode::Forbidden, Some("queue_held".to_owned()))
    );
    let system = admit_as(
        &held,
        SessionsQueueRemove::NAME,
        &ctx("s", None),
        json!({ "queueId": "b" }),
    );
    assert_eq!(refused(system).0, ErrorCode::Forbidden);
    let other = admit_as(
        &held,
        SessionsQueueRemove::NAME,
        &ctx("o", Some("desk-b")),
        json!({ "queueId": "a" }),
    )
    .unwrap();
    assert_eq!(ids(&other.next), ["b"]);
    assert_eq!(
        other.next.session.editing_queued_message_id.as_deref(),
        Some("b")
    );
    let own = admit_as(
        &held,
        SessionsQueueRemove::NAME,
        &ctx("r", Some("desk-a")),
        json!({ "queueId": "b" }),
    )
    .unwrap();
    assert_eq!(own.next.session.editing_queued_message_id, None);
    assert_eq!(
        own.effects,
        [Effect::Publish, Effect::Hold(None), Effect::Drain]
    );

    let mut last = queued();
    last.session.queued_messages.truncate(1);
    let gone = admit_as(
        &state(vec![SessionState::saved(last)]),
        SessionsQueueRemove::NAME,
        &ctx("g", None),
        json!({ "queueId": "a" }),
    )
    .unwrap();
    assert!(gone.next.session.queued_messages.is_empty());
    assert_eq!(gone.next.session.queue_status, None);
}

#[test]
fn an_edit_goes_through_only_over_the_message_it_started_from() {
    let file = |blob: Option<&str>, path: Option<&str>, name: &str| {
        json!({
            "blobId": blob,
            "path": path,
            "name": name,
            "mimeType": "image/png",
            "kind": "image",
            "size": 3,
        })
    };
    let mut value = queued();
    value.session.queued_messages[1].attachments = vec![
        serde_json::from_value(file(Some("blob-1"), None, "one.png")).unwrap(),
        serde_json::from_value(file(None, Some("/w/two.png"), "two.png")).unwrap(),
    ];
    let core = state(vec![SessionState::saved(value)]);
    let update = |expected: Value| {
        admit_as(
            &core,
            SessionsQueueUpdate::NAME,
            &ctx("u", Some("desk-a")),
            json!({ "queueId": "b", "text": "mine", "expected": expected }),
        )
    };
    let remove = |expected: Value| {
        admit_as(
            &core,
            SessionsQueueRemove::NAME,
            &ctx("r", Some("desk-a")),
            json!({ "queueId": "b", "expected": expected }),
        )
    };
    let renamed = json!({ "text": "second", "attachments": [
            file(Some("blob-1"), None, "renamed.png"),
            file(None, Some("/w/two.png"), "other.png"),
        ] });
    let saved = update(renamed.clone()).unwrap();
    assert_eq!(saved.next.session.queued_messages[1].text, "mine");
    assert!(remove(renamed).is_ok());

    let stale = [
        json!({ "text": "Second", "attachments": [
                file(Some("blob-1"), None, "one.png"),
                file(None, Some("/w/two.png"), "two.png"),
            ] }),
        json!({ "text": "second", "attachments": [
                file(None, Some("/w/two.png"), "two.png"),
                file(Some("blob-1"), None, "one.png"),
            ] }),
        json!({ "text": "second", "attachments": [
                file(Some("blob-1"), None, "one.png"),
                file(None, Some("/other/two.png"), "two.png"),
            ] }),
        json!({ "text": "second", "attachments": [file(Some("blob-1"), None, "one.png")] }),
    ];
    for expected in stale {
        for result in [update(expected.clone()), remove(expected)] {
            let error = BackendError::from(result.expect_err("refused"));
            assert_eq!(
                (error.code, error.reason.as_deref()),
                (ErrorCode::Conflict, Some("queued_message_changed"))
            );
            let current: QueuedMessage =
                serde_json::from_value(*error.current.expect("the message as it is now")).unwrap();
            assert_eq!(
                current,
                core.sessions["s1"].value.session.queued_messages[1]
            );
        }
    }

    let unconditional = admit_as(
        &core,
        SessionsQueueUpdate::NAME,
        &ctx("plain", None),
        json!({ "queueId": "b", "text": "plain" }),
    )
    .unwrap();
    assert_eq!(unconditional.next.session.queued_messages[1].text, "plain");
}

#[test]
fn a_fallback_continue_cannot_be_edited_but_can_be_removed() {
    let mut value = queued();
    value.session.queued_messages[0].wake = Some(Wake {
        reason: WakeReason::Fallback,
        summary: Some("Claude Sonnet 5 is overloaded. Continued on GPT-5.".to_owned()),
    });
    let core = state(vec![SessionState::saved(value)]);
    let edit = admit_as(
        &core,
        SessionsQueueUpdate::NAME,
        &ctx("u", None),
        json!({ "queueId": "a", "text": "mine" }),
    );
    let error = BackendError::from(edit.expect_err("refused"));
    assert_eq!(error.reason.as_deref(), Some("wake_not_editable"));
    let removed = admit_as(
        &core,
        SessionsQueueRemove::NAME,
        &ctx("r", None),
        json!({ "queueId": "a" }),
    )
    .unwrap();
    assert_eq!(ids(&removed.next), ["b"]);
}

#[test]
fn a_hold_belongs_to_one_client_until_it_releases_it() {
    let core = state(vec![SessionState::saved(queued())]);
    let hold = |core: &CoreState, client: Option<&str>, queue: &str| {
        admit_as(
            core,
            SessionsQueueHold::NAME,
            &ctx("h", client),
            json!({ "queueId": queue }),
        )
    };
    let release = |core: &CoreState, client: Option<&str>, queue: &str| {
        admit_as(
            core,
            SessionsQueueRelease::NAME,
            &ctx("r", client),
            json!({ "queueId": queue }),
        )
    };
    assert_eq!(
        refused(hold(&core, None, "a")),
        (ErrorCode::Forbidden, Some("client_required".to_owned()))
    );
    assert_eq!(
        refused(hold(&core, Some("desk-a"), "x")).0,
        ErrorCode::NotFound
    );
    let held = hold(&core, Some("desk-a"), "a").unwrap();
    assert_eq!(
        held.next.session.editing_queued_message_id.as_deref(),
        Some("a")
    );
    assert_eq!(
        held.effects,
        [
            Effect::Publish,
            Effect::Hold(Some(QueueHold {
                client_id: ClientId("desk-a".into()),
                queue_id: "a".into(),
            }))
        ]
    );

    let mut holding = state(vec![SessionState::saved(held.next)]);
    held_by(&mut holding, "desk-a", "a");
    for result in [
        hold(&holding, Some("desk-b"), "b"),
        release(&holding, Some("desk-b"), "a"),
    ] {
        assert_eq!(
            refused(result),
            (ErrorCode::Forbidden, Some("queue_held".to_owned()))
        );
    }
    assert_eq!(
        refused(release(&holding, Some("desk-a"), "b")),
        (ErrorCode::BadRequest, Some("hold_mismatch".to_owned()))
    );
    let released = release(&holding, Some("desk-a"), "a").unwrap();
    assert_eq!(released.next.session.editing_queued_message_id, None);
    assert_eq!(
        released.effects,
        [Effect::Publish, Effect::Hold(None), Effect::Drain]
    );
}

#[test]
fn a_hold_is_signed_with_its_client() {
    let params = json!({ "sessionId": "s1", "queueId": "a" });
    let command = parse_command(SessionsQueueHold::NAME, params).unwrap();
    let a = signature(&command, &ctx("h", Some("desk-a")));
    assert_eq!(a, signature(&command, &ctx("h", Some("desk-a"))));
    assert_ne!(a, signature(&command, &ctx("h", Some("desk-b"))));
    let removal = parse_command(
        SessionsQueueRemove::NAME,
        json!({ "sessionId": "s1", "queueId": "a" }),
    )
    .unwrap();
    assert_eq!(
        signature(&removal, &ctx("r", Some("desk-a"))),
        command_signature(&removal)
    );
}

#[test]
fn a_paused_queue_resumes_through_a_continue() {
    let resume = |value: HostSession| {
        admit_as(
            &state(vec![SessionState::saved(value)]),
            SessionsQueueResume::NAME,
            &ctx("resume", None),
            json!({}),
        )
    };
    let mut paused = queued();
    paused.session.queue_status = Some(QueueStatus::Paused);
    for (case, value) in [
        ("active", queued()),
        ("running", {
            let mut busy = busy();
            busy.session.queue_status = Some(QueueStatus::Paused);
            busy
        }),
        ("empty", {
            let mut empty = paused.clone();
            empty.session.queued_messages.clear();
            empty
        }),
    ] {
        assert_eq!(
            refused(resume(value)),
            (ErrorCode::Busy, Some("queue_not_paused".to_owned())),
            "{case}"
        );
    }
    let resumed = resume(paused).unwrap();
    assert_eq!(
        resumed.next.session.queue_status,
        Some(QueueStatus::Resuming)
    );
    assert_eq!(ids(&resumed.next), ["a", "b"]);
    let [
        Effect::Publish,
        Effect::StartRun { .. },
        Effect::Submit(input),
    ] = resumed.effects.as_slice()
    else {
        panic!("{:?}", resumed.effects);
    };
    assert_eq!(input.text, CONTINUE_PROMPT);
    assert!(resumed.checks_reservation);

    let mut session = SessionState::saved(resumed.next.clone());
    session.run = Some(Run::new(resumed.next.run_id.clone().unwrap()));
    let core = state(vec![session]);
    let done = settle(&core, "s1", &TurnOutcome::Completed, 5_000);
    assert_eq!(
        done.next.unwrap().value.session.queue_status,
        Some(QueueStatus::Active)
    );
    assert_eq!(done.effects.last(), Some(&Effect::Drain));
    let (recovered, _, _) = interrupt_recovered(&resumed.next, None, Default::default(), false);
    assert_eq!(recovered.session.queue_status, Some(QueueStatus::Active));
}

fn running_queued() -> (SessionState, String) {
    let (mut current, run) = running("s1");
    current.value.session.queued_messages = vec![message("a", "first")];
    current.value.session.queue_status = Some(QueueStatus::Active);
    (current, run)
}

fn settled(current: SessionState, edit: impl FnOnce(&mut Run), closing: bool) -> Decision {
    let mut current = current;
    edit(current.run.as_mut().unwrap());
    let mut core = state(vec![current]);
    core.closing = closing;
    settle(&core, "s1", &TurnOutcome::Completed, 9_000)
}

#[test]
fn settlement_drains_unless_the_user_stopped_or_storage_failed() {
    let (current, _) = running_queued();
    let drains = |decision: &Decision| decision.effects.last() == Some(&Effect::Drain);
    let status = |decision: &Decision| decision.next.as_ref().unwrap().value.session.queue_status;

    let clean = settled(current.clone(), |_| {}, false);
    assert!(drains(&clean));
    assert_eq!(status(&clean), Some(QueueStatus::Active));

    let stopped = settled(current.clone(), |run| run.cancelled = true, false);
    assert!(!drains(&stopped));
    assert_eq!(status(&stopped), Some(QueueStatus::Paused));

    let mut on_old_harness = current.clone();
    on_old_harness.value.session.harness = codex::ID;
    let switched = settled(on_old_harness, |_| {}, false);
    assert!(drains(&switched));
    assert_eq!(status(&switched), Some(QueueStatus::Active));
    assert!(
        switched.effects.contains(&Effect::Park),
        "{:?}",
        switched.effects
    );
    assert!(clean.effects.contains(&Effect::SchedulePark));

    let failed = {
        let mut core = state(vec![current.clone()]);
        core.closing = false;
        let failure = TurnOutcome::Failed {
            message: "provider exited".into(),
            auth_required: false,
            unavailable: None,
        };
        settle(&core, "s1", &failure, 9_000)
    };
    assert!(drains(&failed));

    let lost = settled(current.clone(), |run| run.storage_failed = true, false);
    assert!(!drains(&lost));
    assert!(!drains(&settled(current.clone(), |_| {}, true)));

    let (empty, _) = running("s1");
    let stopped_empty = settled(empty, |run| run.cancelled = true, false);
    assert!(!drains(&stopped_empty));
    assert_eq!(status(&stopped_empty), None);
}

#[test]
fn a_message_during_a_switched_turn_waits_in_line_and_stops_nothing() {
    let (mut current, _) = running_queued();
    current.value.session.harness = codex::ID;
    let mut core = state(vec![current]);
    core.harnesses.insert(
        codex::ID,
        crate::core::fixtures::descriptor(codex::ID, crate::core::fixtures::every_capability()),
    );
    assert!(switching_turn(&core.sessions["s1"].value));
    let queued = admit_as(
        &core,
        SessionsQueue::NAME,
        &ctx("now", None),
        json!({ "text": "Over to you" }),
    )
    .unwrap();
    assert_eq!(ids(&queued.next), ["a", "now"]);
    assert_eq!(queued.effects, [Effect::Publish, Effect::Drain]);
    assert_eq!(queued.next.status, SessionStatus::Running);
    let ctx = DrainContext {
        switching_turn: true,
        ..open()
    };
    assert_eq!(drain_decision(&queued.next, &ctx), DrainAction::Nothing);

    let (idle_turn, _) = running_queued();
    assert!(!switching_turn(&idle_turn.value));
    let mut recorded = idle_turn.value.clone();
    if let Some(block) = recorded
        .session
        .blocks
        .iter_mut()
        .find(|block| block.id() == "u1")
        && let Block::User(user) = std::sync::Arc::make_mut(block)
    {
        user.turn_model = Some(TurnModel {
            harness: codex::ID,
            id: "codex:gpt".into(),
            name: "gpt".into(),
        });
    }
    assert!(switching_turn(&recorded));
}

#[test]
fn an_ended_hold_and_a_refused_drain_save_the_queue() {
    let mut edited = queued();
    edited.session.editing_queued_message_id = Some("a".into());
    let core = state(vec![SessionState::saved(edited)]);
    let ended = hold_ended(&core, "s1");
    assert_eq!(
        ended
            .next
            .as_ref()
            .unwrap()
            .value
            .session
            .editing_queued_message_id,
        None
    );
    assert!(matches!(
        ended.effects.as_slice(),
        [Effect::Persist { .. }, Effect::Publish]
    ));
    let nothing = hold_ended(&state(vec![SessionState::saved(queued())]), "s1");
    assert!(nothing.next.is_none() && nothing.effects.is_empty());
    let paused = drain_refused(&core, "s1");
    assert_eq!(
        paused.next.unwrap().value.session.queue_status,
        Some(QueueStatus::Paused)
    );
}

#[test]
fn an_agents_head_waits_for_the_users_held_message() {
    let held = minicode_protocol::sessions::SendingMessage {
        id: "mine".into(),
        method: minicode_protocol::sessions::SendingMethod::Send,
        text: "Mine first".into(),
        attachments: Vec::new(),
        presentation: None,
        follow_up: None,
        created: false,
        draft_block_id: None,
        refresh_title: false,
        until: 0,
        refused: None,
    };
    let mut value = queued();
    value.session.sending = vec![held];
    assert_eq!(
        drain_decision(&value, &open()),
        DrainAction::Send(message("a", "first"))
    );
    value.session.queued_messages[0].agent_messages = vec![AgentMessage {
        version: 1,
        kind: minicode_protocol::sessions::AgentMessageKind::Task,
        from: "parent".into(),
        to: "s1".into(),
        body: "Fix it".into(),
        ..AgentMessage::default()
    }];
    assert_eq!(drain_decision(&value, &open()), DrainAction::Nothing);
}
