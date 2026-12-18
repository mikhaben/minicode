#[test]
fn the_hello_carries_this_apps_device_and_build() {
    let device = DeviceIdentity {
        name: "Desk".into(),
        icon: None,
        updated_at: 5,
    };
    let sent = super::options(Some(device.clone()));
    assert_eq!(sent.device, Some(device));
    assert_eq!(sent.version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert!(sent.stamp.is_some(), "a checkout build carries its commit");
    assert_eq!(sent.stamp, super::release().stamp);
}

use minicode_connection::minicode_protocol::sessions::Block;

use super::*;

#[path = "checking_tests.rs"]
mod checking;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{TestAppContext, VisualTestContext};
use minicode_ui::FieldColors;

use crate::app::apply_theme;
use crate::composer::Composer;

fn profile(home: &str) -> Box<MinibotProfile> {
    Box::new(
        serde_json::from_value(serde_json::json!({
            "name": "Mini", "shape": "round", "color": "green", "tone": "brief",
            "onboarded": true, "updatedAt": 1,
            "home": { "sessionId": home, "projectId": "home", "cwd": "/tmp/home" }
        }))
        .expect("profile"),
    )
}

fn open_home(
    cx: &mut TestAppContext,
) -> (
    Entity<Live>,
    Entity<Composer>,
    UnboundedReceiver<Command>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        apply_theme(minicode_theme::MiniMode::Night, cx);
    });
    let (commands, receiver) = unbounded();
    let (composer, cx) = cx.add_window_view(|window, cx| {
        let sink = Some(Sink::Recorded(commands));
        let live = cx.new(|cx| Live::with_sink(Status::Connecting, sink, cx));
        let drafts = cx.new(|_| crate::composer::DraftStore::default());
        Composer::new(live, drafts, window, cx)
    });
    let live = composer.update(cx, |composer, _| composer.live().clone());
    live.update(cx, |live, cx| {
        let open = Status::Open {
            generation: 3,
            environment: "atlas".into(),
        };
        live.apply(Event::Status(open), cx);
        live.apply(Event::Profile(profile("home-1")), cx);
    });
    cx.run_until_parked();
    (live, composer, receiver, cx)
}

#[gpui::test]
fn the_error_cards_retry_resends_the_turn_once_and_leaves_the_draft(cx: &mut TestAppContext) {
    cx.update(|cx| apply_theme(minicode_theme::MiniMode::Night, cx));
    let (commands, mut receiver) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    let shown = live.clone();
    let (_, cx) =
        cx.add_window_view(move |_, cx| crate::conversation::Conversation::new(shown, None, cx));
    live.update(cx, |live, cx| {
        let open = Status::Open {
            generation: 3,
            environment: "atlas".into(),
        };
        live.apply(Event::Status(open), cx);
        live.apply(Event::Profile(profile("home-1")), cx);
        live.home = Some(crate::conversation::tests::failed_session(false));
        cx.notify();
    });
    cx.run_until_parked();
    while receiver.try_recv().is_ok() {}
    let bounds = cx
        .debug_bounds("turn-retry")
        .expect("the Retry button is drawn");
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let send_id = match receiver.try_recv() {
        Ok(Command::Send {
            send_id,
            method,
            text,
            attachments,
            ..
        }) => {
            assert_eq!((method, text.as_str()), (FollowUpMethod::Send, "try again"));
            assert!(attachments.is_empty());
            send_id
        }
        other => panic!("expected one sessions.send, got {other:?}"),
    };
    assert!(receiver.try_recv().is_err(), "a second click sent again");
    live.read_with(cx, |live, _| {
        assert_eq!(live.sending, None);
        assert!(live.resending());
    });
    live.update(cx, |live, cx| {
        live.apply(Event::Command(CommandOutcome::Sent { send_id }), cx)
    });
    live.read_with(cx, |live, _| assert_eq!(live.retrying, None));
}

#[gpui::test]
fn enter_on_the_error_cards_retry_resends_the_turn(cx: &mut TestAppContext) {
    cx.update(|cx| apply_theme(minicode_theme::MiniMode::Night, cx));
    let (commands, mut receiver) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    let shown = live.clone();
    let (_, cx) =
        cx.add_window_view(move |_, cx| crate::conversation::Conversation::new(shown, None, cx));
    live.update(cx, |live, cx| {
        let open = Status::Open {
            generation: 3,
            environment: "atlas".into(),
        };
        live.apply(Event::Status(open), cx);
        live.apply(Event::Profile(profile("home-1")), cx);
        live.home = Some(crate::conversation::tests::failed_session(false));
        cx.notify();
    });
    cx.run_until_parked();
    while receiver.try_recv().is_ok() {}
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Retry");
    assert!(
        matches!(receiver.try_recv(), Ok(Command::Send { .. })),
        "Enter resent the failed turn"
    );
}

const CHART: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="840" height="300"><rect width="840" height="300" fill="red"/></svg>"#;

fn chart(cx: &mut VisualTestContext) -> Result<Decoded, String> {
    let blob = minicode_app_client::rules::blobs::Blob {
        name: "chart.svg".into(),
        mime_type: "image/svg+xml".into(),
        size: CHART.len() as u64,
        bytes: CHART.as_bytes().to_vec(),
    };
    decoded_image(blob, cx.update(|_, cx| cx.svg_renderer()))
}

#[gpui::test]
fn a_reply_photo_is_read_once_drawn_shrunk_or_failed_and_an_oversized_one_stays_a_chip(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| apply_theme(minicode_theme::MiniMode::Night, cx));
    let (commands, mut receiver) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    let shown = live.clone();
    let (_, cx) =
        cx.add_window_view(move |_, cx| crate::conversation::Conversation::new(shown, None, cx));
    let oversized = minicode_app_client::rules::attachments::MAX_ATTACHMENT_BYTES + 1;
    live.update(cx, |live, cx| {
        let open = Status::Open {
            generation: 3,
            environment: "atlas".into(),
        };
        live.apply(Event::Status(open), cx);
        live.home = Some(crate::conversation::tests::imaged_session(&[
            ("blob-1", "chart.svg", 120),
            ("blob-2", "poster.svg", oversized),
        ]));
        cx.notify();
    });
    cx.run_until_parked();
    live.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let mut reads = Vec::new();
    while let Ok(command) = receiver.try_recv() {
        if let Command::ReadBlob { blob_id, size } = command {
            reads.push((blob_id, size));
        }
    }
    assert_eq!(reads, [("blob-1".to_owned(), 120)]);
    let tile = cx.debug_bounds("photo-blob-1").expect("a loading tile");
    assert_eq!(tile.size, gpui::size(gpui::px(18.), gpui::px(18.)));
    assert!(cx.debug_bounds("file-blob-2").is_some());

    let result = chart(cx);
    live.update(cx, |live, cx| {
        live.apply(
            Event::Image {
                blob_id: "blob-1".into(),
                result,
            },
            cx,
        )
    });
    cx.run_until_parked();
    let drawn = cx.debug_bounds("photo-blob-1").expect("the photo is drawn");
    assert_eq!(drawn.size, gpui::size(gpui::px(420.), gpui::px(150.)));

    live.update(cx, |live, cx| {
        live.apply(
            Event::Image {
                blob_id: "blob-1".into(),
                result: Err("Blob blob-1 has an invalid page at offset 0".into()),
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("photo-blob-1").is_none());
    assert!(cx.debug_bounds("file-blob-1").is_some());
    assert!(receiver.try_recv().is_err(), "a failed photo is read again");
}

#[gpui::test]
fn a_sent_photo_is_read_once_and_drawn_120_by_90_beside_its_files(cx: &mut TestAppContext) {
    cx.update(|cx| apply_theme(minicode_theme::MiniMode::Night, cx));
    let (commands, mut receiver) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    let shown = live.clone();
    let (_, cx) =
        cx.add_window_view(move |_, cx| crate::conversation::Conversation::new(shown, None, cx));
    live.update(cx, |live, cx| {
        let open = Status::Open {
            generation: 3,
            environment: "atlas".into(),
        };
        live.apply(Event::Status(open), cx);
        live.home = Some(crate::conversation::tests::attached_session());
        cx.notify();
    });
    cx.run_until_parked();
    let mut reads = Vec::new();
    while let Ok(command) = receiver.try_recv() {
        if let Command::ReadBlob { blob_id, size } = command {
            reads.push((blob_id, size));
        }
    }
    assert_eq!(reads, [("blob-photo".to_owned(), 120)]);
    let tile = cx.debug_bounds("photo-blob-photo").expect("a loading tile");
    assert_eq!(tile.size, gpui::size(gpui::px(120.), gpui::px(90.)));
    let text = cx
        .debug_bounds("file-blob-text")
        .expect("the text file chip");
    let notes = cx
        .debug_bounds("file-/p/notes.md")
        .expect("the path file chip");
    assert!(tile.origin.x < text.origin.x, "{tile:?} {text:?}");
    assert!(
        notes.origin.y >= tile.origin.y + tile.size.height,
        "the path chip wraps under a row capped at 70%: {tile:?} {notes:?}"
    );
    assert_eq!(text.size.height, gpui::px(56.));

    let result = chart(cx);
    live.update(cx, |live, cx| {
        live.apply(
            Event::Image {
                blob_id: "blob-photo".into(),
                result,
            },
            cx,
        )
    });
    cx.run_until_parked();
    let drawn = cx.debug_bounds("photo-blob-photo").expect("the photo");
    assert_eq!(drawn.size, gpui::size(gpui::px(120.), gpui::px(90.)));
}

fn viewer_open(cx: &mut VisualTestContext) -> bool {
    cx.executor()
        .advance_clock(minicode_ui::modal::ENTER + Duration::from_millis(50));
    cx.run_until_parked();
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    cx.debug_bounds("viewer-modal").is_some()
}

fn open_photo(cx: &mut VisualTestContext) {
    let photo = cx.debug_bounds("photo-blob-1").expect("the photo");
    cx.simulate_click(photo.center(), gpui::Modifiers::none());
    assert!(viewer_open(cx), "a click on the photo opens it");
}

#[gpui::test]
fn a_photo_opens_full_size_and_closes_by_its_button_escape_or_the_backdrop(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| apply_theme(minicode_theme::MiniMode::Night, cx));
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, None, cx));
    let shown = live.clone();
    let (_, cx) =
        cx.add_window_view(move |_, cx| crate::conversation::Conversation::new(shown, None, cx));
    let result = chart(cx);
    live.update(cx, |live, cx| {
        let open = Status::Open {
            generation: 3,
            environment: "atlas".into(),
        };
        live.apply(Event::Status(open), cx);
        live.home = Some(crate::conversation::tests::imaged_session(&[(
            "blob-1",
            "chart.svg",
            120,
        )]));
        live.apply(
            Event::Image {
                blob_id: "blob-1".into(),
                result,
            },
            cx,
        );
    });
    cx.run_until_parked();

    open_photo(cx);
    let image = cx
        .debug_bounds("viewer-image")
        .expect("the full-size photo");
    assert_eq!(image.size, gpui::size(gpui::px(840.), gpui::px(300.)));
    cx.simulate_click(image.center(), gpui::Modifiers::none());
    assert!(
        viewer_open(cx),
        "a click on the photo itself closed the viewer"
    );

    let close = cx.debug_bounds("viewer-close").expect("the close button");
    let viewport = cx.update(|window, _| window.viewport_size());
    assert_eq!(close.size, gpui::size(gpui::px(40.), gpui::px(40.)));
    assert_eq!(close.origin.y, gpui::px(16.));
    assert_eq!(
        viewport.width - close.origin.x - close.size.width,
        gpui::px(16.)
    );
    cx.simulate_click(close.center(), gpui::Modifiers::none());
    assert!(!viewer_open(cx), "the close button left the viewer open");

    open_photo(cx);
    cx.simulate_keystrokes("escape");
    assert!(!viewer_open(cx), "Escape left the viewer open");

    open_photo(cx);
    cx.simulate_click(
        gpui::point(gpui::px(30.), gpui::px(200.)),
        gpui::Modifiers::none(),
    );
    assert!(
        !viewer_open(cx),
        "a click beside the photo left the viewer open"
    );
}

#[gpui::test]
fn an_open_socket_waits_for_the_conversation_before_sending_once(cx: &mut TestAppContext) {
    let (commands, mut received) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    let home = crate::conversation::tests::attached_session();
    live.update(cx, |live, cx| {
        live.open_at("atlas");
        live.profile = Some(*profile(&home.session.id));
        live.home = Some(home.clone());
        live.follow_up = FollowUp::Known(FollowUpBehavior::Queue);
        live.apply(Event::Status(Status::Reconnecting { attempt: 1, message: "unreachable".into() }), cx);
        assert!(live.send("During catch-up".into(), cx).is_some());
        live.apply(Event::Status(Status::Open { generation: 2, environment: "atlas".into() }), cx);
        assert_eq!(live.waiting_message(), Some("During catch-up"));
        assert!(received.try_recv().is_err());
        let sync = || serde_json::from_value(serde_json::json!({ "kind": "snapshot", "value": home })).expect("a snapshot of the paired conversation");
        live.simulate_session(sync(), cx);
        live.simulate_session(sync(), cx);
        assert!(matches!(received.try_recv(), Ok(Command::Send { text, .. }) if text == "During catch-up"));
        assert!(received.try_recv().is_err());
    });
}

#[gpui::test]
fn a_resubscribe_keeps_the_home_marked_resyncing_until_its_next_snapshot(cx: &mut TestAppContext) {
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, None, cx));
    let home = crate::conversation::tests::attached_session();
    let value = serde_json::to_value(&home).expect("the home as json");
    let sync = |json: serde_json::Value| -> Box<SessionSync> {
        Box::new(serde_json::from_value(json).expect("a session sync"))
    };
    live.update(cx, |live, cx| {
        live.home = Some(home.clone());
        let gap = sync(serde_json::json!({
            "kind": "delta", "base": home.revision + 7, "value": value, "blocks": [],
        }));
        live.apply(Event::Session(gap), cx);
        assert!(live.resyncing);
        assert!(live.home.is_some(), "the last content stays shown");
        let snapshot = sync(serde_json::json!({ "kind": "snapshot", "value": value }));
        live.apply(Event::Session(snapshot), cx);
        assert!(!live.resyncing);
    });
}

#[gpui::test]
fn a_queue_action_goes_once_and_resume_returns_for_the_next_pause(cx: &mut TestAppContext) {
    let (commands, mut receiver) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    let message = r#"{"id": "q1", "text": "Ship it"}"#;
    let snapshot = |status: &str, messages: &[&str]| -> Event {
        let home = crate::conversation::tests::queued_session(
            false,
            serde_json::json!({"queueStatus": status, "queuePause": "edit"}),
            messages,
        );
        Event::Session(Box::new(
            serde_json::from_value(serde_json::json!({
                "kind": "snapshot",
                "value": serde_json::to_value(home).expect("the home as json"),
            }))
            .expect("a session sync"),
        ))
    };
    let accepted = |key: &str| Event::Request {
        request_id: key.to_owned(),
        outcome: RequestOutcome::Accepted,
    };
    live.update(cx, |live, cx| {
        live.apply(snapshot("paused", &[message]), cx);
        live.discard_queued("q1", cx);
        live.discard_queued("q1", cx);
        live.resume_queue(cx);
        live.resume_queue(cx);
    });
    let mut sent = Vec::new();
    while let Ok(command) = receiver.try_recv() {
        sent.push(format!("{command:?}"));
    }
    assert_eq!(
        sent,
        [
            r#"QueueRemove { session_id: "home-1", queue_id: "q1" }"#,
            r#"QueueResume { session_id: "home-1" }"#,
        ]
    );
    live.update(cx, |live, cx| {
        live.apply(snapshot("active", &[message]), cx);
        live.apply(accepted(QUEUE_RESUME), cx);
        live.apply(snapshot("paused", &[message]), cx);
        assert_eq!(
            live.requests.get(QUEUE_RESUME),
            None,
            "the last pause's Resume still holds this one"
        );
        assert_eq!(
            live.requests.get(&queue_key("q1")),
            Some(&RequestOutcome::Pending)
        );
        live.apply(snapshot("active", &[]), cx);
        live.apply(accepted(&queue_key("q1")), cx);
        assert_eq!(
            live.requests.get(&queue_key("q1")),
            None,
            "an answer for a message already gone was kept"
        );
    });
}

#[gpui::test]
fn marking_seen_asks_the_machine_and_keeps_the_latest_answer(cx: &mut TestAppContext) {
    let (commands, mut receiver) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    live.update(cx, |live, cx| {
        live.home = Some(crate::conversation::tests::failed_session(false));
        live.mark_seen(cx);
        live.apply(Event::Seen(5), cx);
        live.apply(Event::Seen(3), cx);
    });
    match receiver.try_recv() {
        Ok(Command::MarkSeen {
            project_id,
            session_id,
        }) => assert_eq!((project_id.as_str(), session_id.as_str()), ("p1", "home-1")),
        other => panic!("expected sessions.markSeen, got {other:?}"),
    }
    live.read_with(cx, |live, _| assert_eq!(live.seen_at, Some(5)));
}

#[gpui::test]
fn typing_and_enter_send_the_draft_and_a_lost_receipt_retries_the_same_command(
    cx: &mut TestAppContext,
) {
    let (live, composer, mut receiver, cx) = open_home(cx);
    assert!(cx.update(
        |_, cx| cx.has_global::<minicode_theme::MiniTokens>() && cx.has_global::<FieldColors>()
    ));
    cx.simulate_input("Check the sidebar");
    cx.simulate_keystrokes("enter");
    assert!(receiver.try_recv().is_err());
    live.update(cx, |live, cx| {
        let snapshot = serde_json::json!({ "kind": "snapshot", "value": crate::conversation::tests::attached_session() });
        live.simulate_session(serde_json::from_value(snapshot).expect("the first home snapshot"), cx);
    });
    let send_id = match receiver.try_recv() {
        Ok(Command::Send { send_id, text, .. }) => {
            assert_eq!(text, "Check the sidebar");
            send_id
        }
        other => panic!("expected a send, got {other:?}"),
    };
    let lost = CommandOutcome::Uncertain {
        send_id: send_id.clone(),
        command_id: "wire-1".into(),
        method: FollowUpMethod::Send,
    };
    live.update(cx, |live, cx| live.apply(Event::Command(lost), cx));
    cx.simulate_keystrokes("enter");
    assert!(
        receiver.try_recv().is_err(),
        "an uncertain send blocks another send"
    );
    live.update(cx, |live, cx| live.retry(cx));
    match receiver.try_recv() {
        Ok(Command::Retry {
            send_id: retried,
            method,
            command_id,
        }) => assert_eq!(
            (retried, method, command_id),
            (send_id.clone(), FollowUpMethod::Send, "wire-1".into())
        ),
        other => panic!("expected a retry of wire-1, got {other:?}"),
    }
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.field_text(cx)),
        "Check the sidebar"
    );
    let accepted = CommandOutcome::Sent { send_id };
    live.update(cx, |live, cx| live.apply(Event::Command(accepted), cx));
    cx.run_until_parked();
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.field_text(cx)),
        ""
    );
    assert_eq!(live.read_with(cx, |live, _| live.sending.clone()), None);
}

#[gpui::test]
fn a_followed_side_chat_keeps_its_session_when_the_profile_names_another_home(
    cx: &mut TestAppContext,
) {
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, None, cx));
    live.update(cx, |live, cx| {
        live.following = Some("side-1".into());
        live.home = Some(running_home());
        live.apply(Event::Profile(profile("home-1")), cx);
    });
    live.read_with(cx, |live, _| {
        assert_eq!(live.home_id(), Some("side-1"));
        assert!(
            live.home.is_some(),
            "the profile reset the followed session"
        );
    });
}

#[gpui::test]
fn a_conversation_opened_on_a_machine_already_open_knows_its_environment(cx: &mut TestAppContext) {
    let open = Status::Open {
        generation: 1,
        environment: "atlas".into(),
    };
    let live = cx.new(|cx| Live::with_sink(open, None, cx));
    assert_eq!(
        live.read_with(cx, |live, _| live.environment().map(str::to_owned)),
        Some("atlas".to_owned()),
        "a side chat on a connected machine keys its draft without waiting for a status change"
    );
}

#[gpui::test]
fn a_draft_follows_its_conversation(cx: &mut TestAppContext) {
    let (live, composer, _receiver, cx) = open_home(cx);
    cx.simulate_input("for home");
    live.update(cx, |live, cx| {
        live.apply(Event::Profile(profile("home-2")), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.field_text(cx)),
        ""
    );
    live.update(cx, |live, cx| {
        live.apply(Event::Profile(profile("home-1")), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.field_text(cx)),
        "for home"
    );
}

fn running_home() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "running",
        "createdAt": 1, "updatedAt": 3, "runId": "run-2",
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": true,
            "blocks": [
                {"role": "user", "id": "u2", "text": "u2", "turn": {"runId": "run-2", "state": "running"}},
                {"role": "approval", "id": "a2", "text": "Allow a2", "requestId": "r2"},
            ],
        },
    }))
    .expect("a host session")
}

fn cancels(receiver: &mut UnboundedReceiver<Command>) -> usize {
    std::iter::from_fn(|| receiver.try_recv().ok())
        .filter(|command| matches!(command, Command::Cancel { .. }))
        .count()
}

#[gpui::test]
fn a_refused_escape_stop_lets_the_next_double_escape_try_again(cx: &mut TestAppContext) {
    let (live, composer, mut receiver, cx) = open_home(cx);
    live.update(cx, |live, cx| {
        live.home = Some(running_home());
        cx.notify();
    });
    cx.run_until_parked();
    cancels(&mut receiver);
    let double_escape = |cx: &mut VisualTestContext| {
        composer.update(cx, |composer, cx| {
            composer.escape(cx);
            composer.escape(cx);
        })
    };
    double_escape(cx);
    assert_eq!(cancels(&mut receiver), 1, "a double Escape stops the turn");
    double_escape(cx);
    assert_eq!(cancels(&mut receiver), 0, "the same turn is stopped once");
    live.update(cx, |live, cx| {
        let refused = Event::Request {
            request_id: crate::live::STOP.to_owned(),
            outcome: RequestOutcome::Refused("The machine refused".into()),
        };
        live.apply(refused, cx);
    });
    double_escape(cx);
    assert_eq!(
        cancels(&mut receiver),
        1,
        "after a refusal the next double Escape asks again"
    );
}

#[gpui::test]
fn an_approval_is_sent_once_and_an_uncertain_one_retries_its_own_command(cx: &mut TestAppContext) {
    let (live, _composer, mut receiver, cx) = open_home(cx);
    live.update(cx, |live, cx| {
        live.home = Some(running_home());
        live.approve("r2", ApprovalDecision::Allow, cx);
        live.approve("r2", ApprovalDecision::Deny, cx);
    });
    match receiver.try_recv() {
        Ok(Command::Approve {
            run_id,
            request_id,
            decision,
            ..
        }) => assert_eq!(
            (run_id.as_str(), request_id.as_str(), decision),
            ("run-2", "r2", ApprovalDecision::Allow)
        ),
        other => panic!("expected one approval, got {other:?}"),
    }
    assert!(
        receiver.try_recv().is_err(),
        "a pending approval is not sent again"
    );
    let lost = Event::Request {
        request_id: "r2".into(),
        outcome: RequestOutcome::Uncertain {
            command_id: "c7".into(),
            method: RequestMethod::Approve,
        },
    };
    live.update(cx, |live, cx| {
        live.apply(lost, cx);
        live.retry_request("r2", cx);
    });
    match receiver.try_recv() {
        Ok(Command::RetryRequest {
            request_id,
            method,
            command_id,
        }) => assert_eq!(
            (request_id.as_str(), method, command_id.as_str()),
            ("r2", RequestMethod::Approve, "c7")
        ),
        other => panic!("expected the retry, got {other:?}"),
    }
    let refused = Event::Request {
        request_id: "r2".into(),
        outcome: RequestOutcome::Refused("The run ended".into()),
    };
    live.update(cx, |live, cx| {
        live.apply(refused, cx);
        live.approve("r2", ApprovalDecision::Deny, cx);
    });
    assert!(
        matches!(
            receiver.try_recv(),
            Ok(Command::Approve {
                decision: ApprovalDecision::Deny,
                ..
            })
        ),
        "a refused approval can be answered again"
    );
}

#[gpui::test]
fn a_dropped_connection_reads_reconnecting_after_two_seconds_and_offline_after_the_grace(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::machine_status::{Offline, Progress};

    let (commands, _receiver) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    let open = Status::Open {
        generation: 3,
        environment: "atlas".into(),
    };
    live.update(cx, |live, cx| live.apply(Event::Status(open), cx));
    let dropped = Status::Reconnecting {
        attempt: 2,
        message: "refused".into(),
    };
    live.update(cx, |live, cx| live.apply(Event::Status(dropped), cx));
    let state = |cx: &mut TestAppContext| live.read_with(cx, |live, _| live.connection_state());
    assert_eq!(
        state(cx),
        Some(ConnectionState::Connecting { progress: None })
    );
    cx.executor().advance_clock(Duration::from_millis(1_999));
    cx.run_until_parked();
    assert_eq!(
        state(cx),
        Some(ConnectionState::Connecting { progress: None })
    );
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert_eq!(
        state(cx),
        Some(ConnectionState::Connecting {
            progress: Some(Progress::Reconnecting)
        })
    );
    cx.executor().advance_clock(Duration::from_millis(8_000));
    cx.run_until_parked();
    assert!(
        matches!(
            state(cx),
            Some(ConnectionState::Offline(Offline {
                attempt: Some(2),
                ..
            }))
        ),
        "{:?}",
        state(cx)
    );
}

#[gpui::test]
fn a_shown_reconnecting_notice_stays_two_seconds_though_the_link_opens_sooner(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::machine_status::connection_shown;

    let (commands, _receiver) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    let open = || Status::Open {
        generation: 3,
        environment: "atlas".into(),
    };
    live.update(cx, |live, cx| live.apply(Event::Status(open()), cx));
    let dropped = Status::Reconnecting {
        attempt: 1,
        message: "refused".into(),
    };
    live.update(cx, |live, cx| live.apply(Event::Status(dropped), cx));
    let shown_at = |ms: u64, cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
        live.read_with(cx, |live, _| {
            live.connection_state()
                .is_some_and(|state| connection_shown(&state))
        })
    };
    assert!(shown_at(2_000, cx), "the notice shows at 2,000 ms");
    cx.executor().advance_clock(Duration::from_millis(200));
    live.update(cx, |live, cx| live.apply(Event::Status(open()), cx));
    assert!(
        shown_at(1_700, cx),
        "at 3,900 ms the notice that showed at 2,000 ms is still up though the link opened at 2,200 ms"
    );
    assert!(!shown_at(200, cx), "at 4,100 ms the notice is gone");
}

fn pending(send_id: &str) -> Option<Sending> {
    Some(Sending {
        send_id: send_id.into(),
        text: "hello".into(),
        outcome: Outcome::Pending,
    })
}

#[test]
fn a_lost_receipt_keeps_the_send_as_uncertain_until_its_retry_is_accepted() {
    let mut sending = pending("s1");
    let lost = CommandOutcome::Uncertain {
        send_id: "s1".into(),
        command_id: "c1".into(),
        method: FollowUpMethod::Queue,
    };
    assert_eq!(settle(&mut sending, lost), Settled::Kept);
    assert_eq!(
        sending.as_ref().map(|sending| &sending.outcome),
        Some(&Outcome::Uncertain {
            command_id: "c1".into(),
            method: FollowUpMethod::Queue,
        })
    );
    let accepted = CommandOutcome::Sent {
        send_id: "s1".into(),
    };
    assert_eq!(
        settle(&mut sending, accepted),
        Settled::Accepted("s1".into())
    );
    assert_eq!(sending, None);
}

#[test]
fn a_refusal_keeps_its_message_on_the_send() {
    let mut sending = pending("s1");
    let refused = CommandOutcome::Failed {
        send_id: Some("s1".into()),
        message: "refused".into(),
    };
    assert_eq!(settle(&mut sending, refused), Settled::Kept);
    assert_eq!(
        sending.map(|sending| sending.outcome),
        Some(Outcome::Refused("refused".into()))
    );
}

#[test]
fn another_commands_outcome_leaves_the_send_alone() {
    let mut sending = pending("s1");
    let stale = CommandOutcome::Sent {
        send_id: "s0".into(),
    };
    assert_eq!(settle(&mut sending, stale), Settled::Kept);
    let stop_failed = CommandOutcome::Failed {
        send_id: None,
        message: "no run".into(),
    };
    assert_eq!(
        settle(&mut sending, stop_failed),
        Settled::Failure("no run".into())
    );
    assert_eq!(sending, pending("s1"));
}

#[gpui::test]
#[should_panic(expected = "the answer cannot happen: home turn failed-run failed: No access")]
fn a_flow_wait_stops_on_a_turn_that_fails_and_names_its_error(cx: &mut TestAppContext) {
    let (live, _composer, _receiver, cx) = open_home(cx);
    cx.executor().allow_parking();
    live.update(cx, |live, _| live.home = Some(running_home()));
    let (fail, failed) = futures::channel::oneshot::channel::<()>();
    live.update(cx, |_, cx| {
        cx.spawn(async move |live, cx| {
            if failed.await.is_ok() {
                let _closed = live.update(cx, |live, _| {
                    live.home = Some(crate::conversation::tests::failed_session(false));
                });
            }
        })
        .detach();
    });
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        let _ = fail.send(());
    });
    flows::until(cx, &live, "the answer", |_| None::<()>);
}

pub(crate) mod flows;
pub(crate) mod mock_flow;
mod wire;
