use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{IntoElement, Modifiers, Render, TestAppContext, Window, div, prelude::*};
use minicode_connection::minicode_protocol::sessions::{QueuePause, QueueStatus, SessionStatus};
use std::rc::Rc;

struct Host(Entity<Composer>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

#[gpui::test]
fn resume_stays_disabled_with_tooltip_while_a_turn_runs_and_enables_after_settlement(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
    let _view = cx.new(|cx| {
        crate::session_view::SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: "session-rich".into(),
            },
            "session-rich".into(),
            input.clone(),
            fixture.machine.clone(),
            Rc::new(crate::listing::Clock::system()),
            cx,
        )
    });
    until(cx, "backend queue arrives", |cx| {
        input.read(cx).backend_queue.queue.is_some()
    });
    let queue = input.read_with(cx, |input, _| {
        input.backend_queue.queue.clone().expect("served queue")
    });
    queue.update(cx, |queue, cx| {
        queue.source.status = SessionStatus::Running;
        queue.source.session.busy = true;
        queue.source.session.queue_status = Some(QueueStatus::Paused);
        queue.source.session.queue_pause = Some(QueuePause::Refused);
        cx.notify();
    });
    let (_, cx) = cx.add_window_view(|_, _| Host(input.clone()));
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);

    let resume = cx
        .debug_bounds("resume-backend-queue")
        .expect("paused queue keeps Resume visible while turn runs");
    cx.simulate_mouse_move(resume.center(), None, Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip Available once the current turn finishes")
            .is_some(),
        "disabled Resume explains when it becomes available"
    );

    cx.simulate_click(resume.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        fixture.calls("sessions.queue.resume").is_empty(),
        "clicking disabled Resume during an active turn sends no resume request"
    );

    queue.update(cx, |queue, cx| {
        queue.source.status = SessionStatus::Idle;
        queue.source.session.busy = false;
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    let settled_resume = cx
        .debug_bounds("resume-backend-queue")
        .expect("Resume remains visible after settlement");
    cx.simulate_click(settled_resume.center(), Modifiers::none());
    until(cx, "Resume works once the turn settles", |_| {
        !fixture.calls("sessions.queue.resume").is_empty()
    });
}
