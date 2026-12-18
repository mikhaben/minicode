use gpui::{Modifiers, MouseButton, point, px};

use super::*;

const FOLLOW_UPS: [&str; 3] = ["First follow-up", "Second follow-up", "Third follow-up"];

fn frame(flow: &mut Flow) {
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
}

fn row(flow: &mut Flow, id: &str) -> gpui::Bounds<gpui::Pixels> {
    frame(flow);
    flow.cx
        .debug_bounds(format!("backend-queued-{id}").leak())
        .unwrap_or_else(|| panic!("queue row {id}"))
}

fn queued(flow: &mut Flow) -> Vec<String> {
    flow.until("the follow-ups are queued in order", |workspace, cx| {
        let host = live_value(workspace, cx)?;
        FOLLOW_UPS
            .iter()
            .map(|text| {
                host.session
                    .queued_messages
                    .iter()
                    .find(|row| row.text == *text)
                    .map(|row| row.id.clone())
            })
            .collect()
    })
}

fn queue_order(workspace: &Workspace, cx: &App) -> Option<Vec<String>> {
    Some(
        live_value(workspace, cx)?
            .session
            .queued_messages
            .iter()
            .map(|row| row.id.clone())
            .collect(),
    )
}

#[gpui::test]
fn queue_drag_reaches_the_next_turn(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.workspace.update(flow.cx, |workspace, _| {
        workspace
            .settings
            .set(device::FOLLOW_UP, "queue")
            .expect("the follow-up is saved")
    });
    let session = flow.first_idle();
    flow.open(&session);
    flow.until_action("an idle session offers Send", ComposerPrimaryAction::Send);
    flow.send("Start the queued work");
    let approval = flow.approval();
    for text in FOLLOW_UPS {
        flow.send(text);
        flow.until_sent_as("sessions.queue", text);
    }
    let ids = queued(&mut flow);
    let (first, second, third) = (ids[0].clone(), ids[1].clone(), ids[2].clone());
    assert_eq!(
        flow.until("the queue lists the follow-ups", |workspace, cx| {
            queue_order(workspace, cx)
        }),
        [first.as_str(), second.as_str(), third.as_str()]
    );

    let target = row(&mut flow, &first).top() + px(2.);
    let from = row(&mut flow, &third);
    let grab = point(from.left() + px(44.), from.center().y);
    flow.cx.simulate_mouse_move(grab, None, Modifiers::none());
    frame(&mut flow);
    flow.cx
        .simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    frame(&mut flow);
    for y in [grab.y - px(8.), target] {
        flow.cx
            .simulate_mouse_move(point(grab.x, y), Some(MouseButton::Left), Modifiers::none());
        frame(&mut flow);
    }
    flow.cx
        .simulate_mouse_up(point(grab.x, target), MouseButton::Left, Modifiers::none());
    frame(&mut flow);

    flow.until_sent_with(
        "\"method\":\"sessions.queue.move\"",
        &[third.as_str(), first.as_str()],
    );
    flow.until(
        "the daemon's queue starts with the dragged row",
        |workspace, cx| {
            (queue_order(workspace, cx)? == [third.as_str(), first.as_str(), second.as_str()])
                .then_some(())
        },
    );

    flow.allow(approval);
    flow.until(
        "the next turn takes the dragged message",
        |workspace, cx| {
            let host = live_value(workspace, cx)?;
            user_texts(host)
                .iter()
                .any(|text| text == FOLLOW_UPS[2])
                .then_some(())
        },
    );
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        let host = live_value(workspace, cx).expect("live session");
        let texts = user_texts(host);
        let started = texts
            .iter()
            .position(|text| text == "Start the queued work")
            .expect("the first turn");
        assert_eq!(texts[started + 1], FOLLOW_UPS[2]);
        assert!(!texts.iter().any(|text| text == FOLLOW_UPS[0]));
        assert_eq!(
            queue_order(workspace, cx).expect("live queue"),
            [first.as_str(), second.as_str()]
        );
    });
    assert_eq!(flow.problems(), Vec::<String>::new());
}
