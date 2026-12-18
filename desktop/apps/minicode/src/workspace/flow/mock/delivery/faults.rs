use super::*;
use crate::support::mock_fault::{FaultControl, wire_error};
use minicode_connection::minicode_protocol::sessions::SessionsQueue;
use minicode_ui::a11y::{Control, Tree};
use serde_json::json;

#[gpui::test]
fn a_refused_message_leaves_the_transcript_and_returns_to_the_composer(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    journey.send_enabled(false);
    let gate = journey.transport.next(
        "sessions.send",
        transport::Outcome::Refuse { uncertain: false },
        true,
    );
    let text = "Refused by the daemon";
    journey.type_text(text);
    journey.click("composer-send");
    assert_eq!(journey.prompt_ids(text).len(), 1);
    assert_eq!(journey.text(), "");
    gate.release();
    journey.restored(text);
    assert!(journey.prompt_ids(text).is_empty());
    assert!(
        journey
            .flow
            .view()
            .read_with(journey.flow.cx, |view, _| view.outgoing().is_empty())
    );
    assert!(journey.flow.cx.read(|cx| {
        live_value(journey.flow.workspace.read(cx), cx)
            .expect("live session")
            .session
            .sending
            .is_empty()
    }));
}

fn controls(journey: &mut Journey) -> Vec<Control> {
    journey.flow.cx.update(|window, _| window.refresh());
    journey.flow.cx.run_until_parked();
    journey
        .flow
        .cx
        .update(|window, _| Tree::read(window))
        .expect("native reader tree")
        .controls()
}

fn until_controls(journey: &mut Journey, label: &str, ready: impl Fn(&[Control]) -> bool) {
    let started = Instant::now();
    loop {
        let controls = controls(journey);
        if ready(&controls) {
            return;
        }
        assert!(started.elapsed() < WAIT, "{label}: {controls:?}");
        std::thread::sleep(POLL);
    }
}

#[gpui::test]
fn a_queue_row_already_being_sent_shows_steering_but_other_refusals_stay_alerts(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    journey.running("Keep running");
    journey.flow.cx.simulate_a11y_activation();
    let control = FaultControl::open(journey._runtime.handle(), &journey._server);
    let receipt = journey.flow.call::<SessionsQueue>(
        serde_json::from_value(json!({"sessionId":"session-6", "text":"Already going"}))
            .expect("queued message"),
    );
    let id = receipt.command_id;
    journey
        .flow
        .until("the queued row arrives", |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .queued_messages
                .iter()
                .any(|row| row.id == id)
                .then_some(())
        });
    let baseline = controls(&mut journey)
        .iter()
        .filter(|row| row.role == "Alert")
        .count();
    let mut refusal = wire_error("conflict", "There is no running turn to steer");
    refusal["reason"] = json!("not_running");
    control.send(json!({"action":"fail", "method":"sessions.queue.remove", "error":refusal}));
    let remove = format!("remove-backend-{id}");
    let bounds = journey.locate(&remove);
    journey
        .flow
        .cx
        .simulate_mouse_move(bounds.center(), None, Modifiers::none());
    journey.press(&remove);
    let started = Instant::now();
    while !journey.flow.cx.has_pending_prompt() {
        journey.flow.cx.run_until_parked();
        assert!(
            started.elapsed() < WAIT,
            "the unrelated refusal opens a native alert"
        );
        std::thread::sleep(POLL);
    }
    journey.flow.cx.simulate_prompt_answer("OK");
    let mut refusal = wire_error(
        "busy",
        "this queued message is being prepared or delivered to the harness; wait for its delivery result",
    );
    refusal["reason"] = json!("session_busy");
    control.send(json!({"action":"fail", "method":"sessions.queue.remove", "error":refusal}));
    journey.press(&remove);
    journey.flow.until_sent("sessions.queue.remove", 2);
    journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, cx| {
            let host = live_value(workspace, cx).expect("running queue source");
            assert!(
                host.session.busy,
                "the native session's running flag is served: {:?}",
                host.status
            );
        });
    until_controls(
        &mut journey,
        "the row shows on its way without a second alert",
        |rows| {
            rows.contains(&Control::new("Status", "Steering…"))
                && rows.iter().filter(|row| row.role == "Alert").count() == baseline
        },
    );
    assert!(
        !journey.flow.cx.has_pending_prompt(),
        "session_busy does not open another alert"
    );
    journey.press(&format!("steer-backend-{id}"));
    journey.flow.cx.run_until_parked();
    assert!(
        !journey.shows(&remove),
        "the on-its-way row offers no Remove"
    );
    assert_eq!(journey.calls("sessions.queue.remove").len(), 2);
    assert!(
        journey.calls("sessions.queue.steer").is_empty(),
        "Steering is disabled"
    );
}
