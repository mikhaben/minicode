use super::*;

fn checked_home(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<Live>,
    futures::channel::mpsc::UnboundedReceiver<Command>,
    HostSession,
) {
    let (commands, received) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    let mut home = crate::conversation::tests::attached_session();
    home.run_id = Some("run-1".into());
    live.update(cx, |live, cx| {
        live.open_at("atlas");
        live.profile = Some(*profile(&home.session.id));
        live.home = Some(home.clone());
        live.follow_up = FollowUp::Known(FollowUpBehavior::Queue);
        live.apply(
            Event::Status(Status::Open {
                generation: 2,
                environment: "atlas".into(),
            }),
            cx,
        );
        live.resyncing = false;
        live.set_checking(true, cx);
        assert!(live.send("While checking".into(), cx).is_some());
        assert_eq!(live.waiting_message(), Some("While checking"));
    });
    (live, received, home)
}

#[gpui::test]
fn a_message_sent_while_an_open_socket_is_checked_waits_and_a_healthy_answer_sends_it_once(
    cx: &mut TestAppContext,
) {
    let (live, mut received, _) = checked_home(cx);
    assert!(
        received.try_recv().is_err(),
        "nothing goes onto a socket under a check"
    );
    live.update(cx, |live, cx| {
        live.set_checking(false, cx);
        live.set_checking(false, cx);
    });
    assert!(
        matches!(received.try_recv(), Ok(Command::Send { text, session_id, .. }) if text == "While checking" && session_id == "home-1")
    );
    assert!(received.try_recv().is_err());
    live.read_with(cx, |live, _| assert_eq!(live.waiting_message(), None));
}

#[gpui::test]
fn a_check_that_drops_the_socket_waits_for_the_conversation_and_refuses_a_changed_run(
    cx: &mut TestAppContext,
) {
    let (live, mut received, home) = checked_home(cx);
    live.update(cx, |live, cx| {
        live.apply(
            Event::Status(Status::Reconnecting {
                attempt: 1,
                message: "unresponsive".into(),
            }),
            cx,
        );
        live.set_checking(false, cx);
        live.apply(
            Event::Status(Status::Open {
                generation: 3,
                environment: "atlas".into(),
            }),
            cx,
        );
        assert_eq!(
            live.waiting_message(),
            Some("While checking"),
            "a new socket alone is not enough"
        );
        let mut changed = home.clone();
        changed.run_id = Some("run-2".into());
        let sync =
            serde_json::from_value(serde_json::json!({ "kind": "snapshot", "value": changed }))
                .expect("a snapshot");
        live.simulate_session(sync, cx);
    });
    assert!(
        received.try_recv().is_err(),
        "a changed run is never steered unknowingly"
    );
    live.read_with(cx, |live, _| {
        assert_eq!(live.waiting_message(), None);
        assert!(matches!(&live.sending, Some(Sending { outcome: Outcome::Refused(reason), text, .. }) if reason.contains("conversation changed") && text == "While checking"));
    });
}

#[gpui::test]
fn an_open_socket_under_a_check_reads_checking_after_two_seconds(cx: &mut TestAppContext) {
    use minicode_app_client::rules::machine_status::Progress;

    let (live, _received, _) = checked_home(cx);
    let state = |cx: &mut TestAppContext| live.read_with(cx, |live, _| live.connection_state());
    assert_eq!(state(cx), Some(ConnectionState::Connected));
    cx.executor().advance_clock(Duration::from_millis(2_000));
    cx.run_until_parked();
    assert_eq!(
        state(cx),
        Some(ConnectionState::Connecting {
            progress: Some(Progress::Checking)
        })
    );
    live.update(cx, |live, cx| live.set_checking(false, cx));
    assert_eq!(state(cx), Some(ConnectionState::Connected));
}
