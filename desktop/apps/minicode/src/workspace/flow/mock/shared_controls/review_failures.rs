use super::*;
use crate::support::mock_fault::{FaultControl, wire_error};
use minicode_connection::minicode_protocol::sessions::{SessionCancelParams, SessionsCancel};
use serde_json::json;

fn keyboard_press(flow: &mut Flow, name: &str) {
    flow.cx.update(|window, _| window.activate_window());
    flow.cx.simulate_a11y_activation();
    let mut passed = Vec::new();
    for _ in 0..400 {
        flow.cx.update(|window, cx| {
            window.focus_next(cx);
            window.refresh();
        });
        flow.cx.run_until_parked();
        let focused = flow
            .cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .map(|control| control.name);
        if focused.as_deref() == Some(name) {
            flow.cx.simulate_keystrokes("enter");
            flow.cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").expect("key"),
            });
            flow.cx.run_until_parked();
            return;
        }
        passed.push(focused);
    }
    panic!("Tab never reaches {name}: {passed:?}");
}

#[gpui::test]
fn a_refused_keep_refreshes_the_checkpoint_before_the_user_retries(cx: &mut TestAppContext) {
    let (mut flow, server, runtime) = demo_flow(cx, "agents").expect("isolated mock server");
    prepare(&mut flow);
    flow.open("agent-parent");
    flow.call::<SessionsCancel>(SessionCancelParams {
        session_id: "agent-parent".into(),
        run_id: None,
        agents: Some(true),
        app: None,
    });
    flow.until("the current turn settles", |workspace, cx| {
        (!live_value(workspace, cx)?.session.busy).then_some(())
    });
    minicode_launch::testing::render_frame(flow.cx);
    let read_before = calls(&flow, "checkpoints.status").len();
    let control = FaultControl::open(runtime.handle(), &server);
    control.send(json!({
        "action": "fail", "method": "checkpoints.keep", "times": 1,
        "error": wire_error("conflict", "The checkpoint revision changed")
    }));
    keyboard_press(&mut flow, "Keep");
    assert_eq!(calls(&flow, "checkpoints.keep").len(), 1);
    let view = flow.view();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        minicode_launch::testing::render_frame(flow.cx);
        if flow
            .cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .is_some_and(|tree| {
                tree.controls()
                    .iter()
                    .any(|control| control.role == "Alert")
            })
        {
            break;
        }
        assert!(Instant::now() < deadline, "Keep refusal is shown");
        flow.cx.executor().advance_clock(Duration::from_millis(10));
        flow.cx.run_until_parked();
    }
    flow.cx.run_until_parked();
    assert!(
        calls(&flow, "checkpoints.status").len() > read_before,
        "a refused Keep rereads the checkpoint rather than retaining a stale revision"
    );
    assert_eq!(calls(&flow, "checkpoints.keep").len(), 1);
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, cx| {
            open_view(workspace).entity_id() == view.entity_id()
                && live_value(workspace, cx).is_some_and(|host| host.session.id == "agent-parent")
        }),
        "the refusal does not leave its conversation"
    );
    keyboard_press(&mut flow, "Keep");
    let sent = flow.sent.clone();
    flow.until("the retry is sent once", |_, _| {
        (requests(&sent, "checkpoints.keep").len() == 2).then_some(())
    });
}
