use super::drag::MOVE;
use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::support::mock_fault::{FaultControl, wire_error};
use gpui::{
    Bounds, IntoElement, Modifiers, MouseButton, Pixels, Point, Render, TestAppContext,
    VisualTestContext, Window, div, point, prelude::*, px,
};
use minicode_connection::minicode_protocol::sessions::{
    SessionQueueParams, SessionQueueRemoveParams, SessionsQueue, SessionsQueueRemove,
};
use minicode_ui::reorder::MAKE_ROOM;
use serde_json::json;
use std::rc::Rc;

const SESSION: &str = "session-rich";

struct Rig {
    fixture: Fixture,
    control: FaultControl,
    input: Entity<Composer>,
    queue: Entity<Queue>,
    _view: Entity<crate::session_view::SessionView>,
}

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

fn setup(cx: &mut TestAppContext) -> Rig {
    let fixture = Fixture::new(cx);
    let control = fixture.faults();
    cx.update(minicode_ui::locator::start_locating);
    let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
    let view = cx.new(|cx| {
        crate::session_view::SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: SESSION.into(),
            },
            SESSION.into(),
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
    Rig {
        fixture,
        control,
        input,
        queue,
        _view: view,
    }
}

fn queue_more(rig: &Rig, text: &str, cx: &mut TestAppContext) -> String {
    let receipt = rig.control.call::<SessionsQueue>(SessionQueueParams {
        session_id: SESSION.into(),
        text: text.into(),
        attachments: Vec::new(),
        presentation: None,
        follow_up: Some(minicode_connection::minicode_protocol::settings::FollowUpBehavior::Queue),
        undo_ms: None,
        app: None,
    });
    let id = receipt.command_id;
    until(cx, "the queued row reaches the composer", |cx| {
        server_order(rig, cx).contains(&id)
    });
    id
}

fn three_rows(rig: &Rig, cx: &mut TestAppContext) -> [String; 3] {
    let first = served(rig, cx)
        .first()
        .cloned()
        .expect("the demo queue's row");
    let second = queue_more(rig, "Then rerun the native gate", cx);
    let third = queue_more(rig, "And post the gate link", cx);
    assert_eq!(
        served(rig, cx),
        [first.as_str(), second.as_str(), third.as_str()]
    );
    [first, second, third]
}

fn server_order(rig: &Rig, cx: &App) -> Vec<String> {
    rig.queue
        .read(cx)
        .source
        .session
        .queued_messages
        .iter()
        .map(|message| message.id.clone())
        .collect()
}

fn served(rig: &Rig, cx: &mut TestAppContext) -> Vec<String> {
    cx.read(|cx| server_order(rig, cx))
}

fn shown(rig: &Rig, cx: &mut TestAppContext) -> Vec<String> {
    cx.read(|cx| shown_order(rig, cx))
}

fn shown_order(rig: &Rig, cx: &App) -> Vec<String> {
    rig.queue
        .read(cx)
        .shown_messages()
        .into_iter()
        .map(|message| message.id)
        .collect()
}

fn moves(rig: &Rig) -> Vec<serde_json::Value> {
    rig.fixture.calls("sessions.queue.move")
}

fn mount<'a>(rig: &Rig, cx: &'a mut TestAppContext) -> &'a mut VisualTestContext {
    let (_, cx) = cx.add_window_view(|_, _| Host(rig.input.clone()));
    frame(cx);
    cx
}

fn frame(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn settle(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(MAKE_ROOM.duration);
    frame(cx);
}

fn row(id: &str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds(format!("backend-queued-{id}").leak())
        .unwrap_or_else(|| panic!("queue row {id}"))
}

fn rendered(ids: &[String], cx: &mut VisualTestContext) -> Vec<String> {
    let mut placed: Vec<_> = ids
        .iter()
        .map(|id| (row(id, cx).top(), id.clone()))
        .collect();
    placed.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("finite row tops"));
    placed.into_iter().map(|(_, id)| id).collect()
}

fn grab_point(id: &str, cx: &mut VisualTestContext) -> Point<Pixels> {
    let bounds = row(id, cx);
    point(bounds.left() + px(44.), bounds.center().y)
}

fn press(id: &str, cx: &mut VisualTestContext) -> Point<Pixels> {
    let at = grab_point(id, cx);
    cx.simulate_mouse_move(at, None, Modifiers::none());
    frame(cx);
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    frame(cx);
    at
}

fn pull(at: Point<Pixels>, y: Pixels, cx: &mut VisualTestContext) -> Point<Pixels> {
    let to = point(at.x, y);
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    frame(cx);
    to
}

fn lift(id: &str, cx: &mut VisualTestContext) -> Point<Pixels> {
    let at = press(id, cx);
    pull(at, at.y - px(8.), cx)
}

fn release(at: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    frame(cx);
}

fn drag_to(id: &str, y: Pixels, cx: &mut VisualTestContext) {
    let at = lift(id, cx);
    let at = pull(at, y, cx);
    release(at, cx);
}

fn hold_moves(rig: &Rig) {
    rig.control
        .send(json!({ "action": "hold", "method": "sessions.queue.move" }));
}

fn release_moves(rig: &Rig) {
    rig.control
        .send(json!({ "action": "release", "method": "sessions.queue.move" }));
}

fn settled(rig: &Rig, cx: &App) -> bool {
    let queue = rig.queue.read(cx);
    !queue.pending.contains(MOVE) && queue.drag.placing.is_none()
}

#[gpui::test]
fn a_queue_drag_of_the_third_row_above_the_first_sends_one_move_before_it(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    hold_moves(&rig);
    let cx = mount(&rig, cx);
    let top = row(&first, cx).top();
    drag_to(&third, top + px(2.), cx);
    until(cx, "the move leaves for the machine", |_| {
        moves(&rig).len() == 1
    });
    settle(cx);
    let ids = [first.clone(), second.clone(), third.clone()];
    assert_eq!(
        rendered(&ids, cx),
        [third.as_str(), first.as_str(), second.as_str()],
        "the drop shows its order before the machine answers"
    );
    assert_eq!(
        served(&rig, cx),
        [first.as_str(), second.as_str(), third.as_str()],
        "the held move has not reached the queue yet"
    );
    release_moves(&rig);
    until(cx, "the machine reorders its queue", |cx| {
        settled(&rig, cx)
            && server_order(&rig, cx) == [third.as_str(), first.as_str(), second.as_str()]
    });
    let calls = moves(&rig);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({ "sessionId": SESSION, "queueId": third, "beforeQueueId": first })
    );
    settle(cx);
    assert_eq!(
        rendered(&ids, cx),
        [third.as_str(), first.as_str(), second.as_str()]
    );
}

#[gpui::test]
fn a_queue_drag_past_the_last_row_moves_to_the_end_without_a_before_id(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    let cx = mount(&rig, cx);
    let bottom = row(&third, cx).bottom();
    drag_to(&first, bottom + px(24.), cx);
    until(cx, "the machine moves the row to the end", |cx| {
        settled(&rig, cx)
            && server_order(&rig, cx) == [second.as_str(), third.as_str(), first.as_str()]
    });
    let calls = moves(&rig);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({ "sessionId": SESSION, "queueId": first })
    );
    assert!(calls[0]["params"].get("beforeQueueId").is_none());
}

#[gpui::test]
fn a_refused_queue_drag_restores_the_machine_order_and_prompts_like_other_refusals(
    cx: &mut TestAppContext,
) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    rig.control.send(json!({
        "action": "fail", "method": "sessions.queue.move",
        "error": wire_error("conflict", "queued message is sending")
    }));
    let cx = mount(&rig, cx);
    let top = row(&first, cx).top();
    drag_to(&third, top + px(2.), cx);
    until(cx, "the machine refuses the move", |cx| {
        moves(&rig).len() == 1 && settled(&rig, cx)
    });
    cx.run_until_parked();
    let prompt = cx
        .pending_prompt()
        .expect("a dialog says the move was refused");
    assert!(prompt.0.contains("queued message is sending"), "{prompt:?}");
    assert_eq!(
        served(&rig, cx),
        [first.as_str(), second.as_str(), third.as_str()]
    );
    assert_eq!(
        shown(&rig, cx),
        [first.as_str(), second.as_str(), third.as_str()]
    );
    settle(cx);
    assert!(cx.debug_bounds("queue-notice").is_none());
    let ids = [first.clone(), second.clone(), third.clone()];
    assert_eq!(
        rendered(&ids, cx),
        [first.as_str(), second.as_str(), third.as_str()]
    );
}

#[gpui::test]
fn escape_cancels_a_lifted_queue_drag_and_sends_nothing(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    let cx = mount(&rig, cx);
    let home = row(&third, cx).top();
    let at = lift(&third, cx);
    let top = row(&first, cx).top();
    let at = pull(at, top + px(2.), cx);
    assert_eq!(
        rig.queue.read_with(cx, |queue, _| queue.drag.list.slot()),
        Some((2, 0))
    );
    cx.simulate_keystrokes("escape");
    frame(cx);
    rig.queue.read_with(cx, |queue, _| {
        assert!(queue.drag.pressed.is_none());
        assert!(queue.drag.list.lifted().is_none());
    });
    settle(cx);
    assert_eq!(row(&third, cx).top(), home, "the row flies home");
    release(at, cx);
    cx.run_until_parked();
    assert!(moves(&rig).is_empty());
    assert_eq!(
        shown(&rig, cx),
        [first.as_str(), second.as_str(), third.as_str()]
    );
}

fn edit_in_composer(rig: &Rig, id: &str, cx: &mut VisualTestContext) {
    let at = row(id, cx).center();
    cx.simulate_mouse_move(at, None, Modifiers::none());
    frame(cx);
    let edit = minicode_launch::testing::locate(
        cx,
        &minicode_ui::locator::Find::Id(format!("edit-backend-{id}")),
        None,
    )
    .unwrap_or_else(|| panic!("Edit on {id}"))
    .bounds;
    cx.simulate_click(edit.center(), Modifiers::none());
    until(cx, "the edit holds its row", |cx| {
        rig.queue
            .read(cx)
            .edit
            .as_ref()
            .is_some_and(|edit| edit.message.id == id && matches!(edit.hold, EditHold::Held { .. }))
    });
    frame(cx);
}

#[gpui::test]
fn a_queue_drag_stays_within_its_run_and_never_crosses_an_edited_row(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    let fourth = queue_more(&rig, "Last, tidy the changelog", cx);
    let cx = mount(&rig, cx);
    edit_in_composer(&rig, &second, cx);
    assert!(
        cx.debug_bounds(format!("queue-grip-{first}").leak())
            .is_none(),
        "a row alone in its run has nowhere to go"
    );
    assert!(
        cx.debug_bounds(format!("queue-grip-{second}").leak())
            .is_none()
    );
    assert!(
        cx.debug_bounds(format!("queue-grip-{third}").leak())
            .is_some()
    );
    assert!(
        cx.debug_bounds(format!("queue-grip-{fourth}").leak())
            .is_some()
    );
    let edited = row(&second, cx);
    let at = lift(&fourth, cx);
    let top = row(&first, cx).top();
    let at = pull(at, top + px(2.), cx);
    assert_eq!(
        rig.queue.read_with(cx, |queue, _| queue.drag.list.slot()),
        Some((1, 0)),
        "the lift spans only the run below the edited row"
    );
    assert!(
        row(&fourth, cx).top() >= edited.bottom(),
        "the lifted row never covers the edited row"
    );
    assert_eq!(row(&second, cx), edited, "the edited row stays put");
    release(at, cx);
    until(cx, "the machine reorders the run", |cx| {
        settled(&rig, cx)
            && server_order(&rig, cx)
                == [
                    first.as_str(),
                    second.as_str(),
                    fourth.as_str(),
                    third.as_str(),
                ]
    });
    let calls = moves(&rig);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({ "sessionId": SESSION, "queueId": fourth, "beforeQueueId": third })
    );
}

#[gpui::test]
fn a_held_queue_drag_whose_link_drops_retries_the_same_command_and_applies_once(
    cx: &mut TestAppContext,
) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    hold_moves(&rig);
    let cx = mount(&rig, cx);
    let top = row(&first, cx).top();
    drag_to(&third, top + px(2.), cx);
    until(cx, "the move leaves for the machine", |_| {
        moves(&rig).len() == 1
    });
    let revision = rig.queue.read_with(cx, |queue, _| queue.source.revision);
    rig.control.drop_link();
    until(cx, "the dropped move is uncertain", |cx| {
        rig.queue.read(cx).uncertain.contains_key(MOVE)
    });
    assert_eq!(
        shown(&rig, cx),
        [first.as_str(), second.as_str(), third.as_str()],
        "an unconfirmed move shows the machine's order"
    );
    rig.control.release_link();
    until(cx, "the link reopens", |cx| rig.queue.read(cx).online(cx));
    release_moves(&rig);
    frame(cx);
    let retry = minicode_launch::testing::locate(
        cx,
        &minicode_ui::locator::Find::Id("retry-backend-move".into()),
        None,
    )
    .expect("the uncertain move offers Retry")
    .bounds;
    cx.simulate_click(retry.center(), Modifiers::none());
    until(cx, "the retry leaves for the machine", |_| {
        moves(&rig).len() == 2
    });
    until(cx, "the machine applies the move", |cx| {
        settled(&rig, cx)
            && !rig.queue.read(cx).uncertain.contains_key(MOVE)
            && server_order(&rig, cx) == [third.as_str(), first.as_str(), second.as_str()]
    });
    let calls = moves(&rig);
    assert_eq!(calls.len(), 2);
    assert!(calls[0]["commandId"].as_str().is_some());
    assert_eq!(calls[0]["commandId"], calls[1]["commandId"]);
    assert_eq!(calls[0]["params"], calls[1]["params"]);
    assert_eq!(
        rig.queue.read_with(cx, |queue, _| queue.source.revision),
        revision + 1,
        "the retried command is applied once"
    );
}

#[gpui::test]
fn a_queue_drag_survives_session_updates_and_drops_where_the_pointer_is(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    let cx = mount(&rig, cx);
    let at = lift(&third, cx);
    assert_eq!(
        rig.queue
            .read_with(cx, |queue, _| queue.drag.list.lifted().cloned()),
        Some(third.clone())
    );
    let fourth = queue_more(&rig, "Last, tidy the changelog", cx);
    rig.queue.update(cx, |queue, cx| {
        for _ in 0..3 {
            let host = queue.source.clone();
            queue.sync(&host, cx);
        }
    });
    frame(cx);
    assert_eq!(
        rig.queue
            .read_with(cx, |queue, _| queue.drag.list.lifted().cloned()),
        Some(third.clone()),
        "unrelated updates keep the lift"
    );
    let top = row(&first, cx).top();
    let at = pull(at, top + px(2.), cx);
    release(at, cx);
    until(cx, "the machine reorders its queue", |cx| {
        settled(&rig, cx)
            && server_order(&rig, cx)
                == [
                    third.as_str(),
                    first.as_str(),
                    second.as_str(),
                    fourth.as_str(),
                ]
    });
    let calls = moves(&rig);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({ "sessionId": SESSION, "queueId": third, "beforeQueueId": first })
    );
}

#[gpui::test]
fn a_queue_drag_cancels_when_the_lifted_message_leaves_the_queue(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    let cx = mount(&rig, cx);
    let at = lift(&third, cx);
    rig.control
        .call::<SessionsQueueRemove>(SessionQueueRemoveParams {
            session_id: SESSION.into(),
            queue_id: third.clone(),
            expected: None,
            app: None,
        });
    until(cx, "the lifted message leaves the queue", |cx| {
        !server_order(&rig, cx).contains(&third)
    });
    rig.queue.read_with(cx, |queue, _| {
        assert!(queue.drag.pressed.is_none());
        assert!(queue.drag.list.lifted().is_none());
    });
    let top = row(&first, cx).top();
    let at = pull(at, top + px(2.), cx);
    release(at, cx);
    cx.run_until_parked();
    assert!(moves(&rig).is_empty());
    assert_eq!(served(&rig, cx), [first.as_str(), second.as_str()]);
}

#[gpui::test]
fn pressing_a_queue_row_without_moving_past_the_lift_sends_no_queue_drag(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    let cx = mount(&rig, cx);
    let at = press(&third, cx);
    let at = pull(at, at.y - px(1.), cx);
    assert!(
        rig.queue
            .read_with(cx, |queue, _| queue.drag.list.lifted().is_none())
    );
    release(at, cx);
    let at = grab_point(&second, cx);
    cx.simulate_click(at, Modifiers::none());
    frame(cx);
    cx.run_until_parked();
    assert!(moves(&rig).is_empty());
    assert_eq!(
        shown(&rig, cx),
        [first.as_str(), second.as_str(), third.as_str()]
    );
    assert!(
        rig.queue
            .read_with(cx, |queue, _| queue.drag.pressed.is_none())
    );
}

#[gpui::test]
fn a_queue_drag_dropped_while_a_move_is_pending_returns_home(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    hold_moves(&rig);
    let cx = mount(&rig, cx);
    let top = row(&first, cx).top();
    drag_to(&third, top + px(2.), cx);
    until(cx, "the move leaves for the machine", |_| {
        moves(&rig).len() == 1
    });
    settle(cx);
    let top = row(&third, cx).top();
    drag_to(&second, top + px(2.), cx);
    cx.run_until_parked();
    assert_eq!(moves(&rig).len(), 1, "one move at a time");
    settle(cx);
    let ids = [first.clone(), second.clone(), third.clone()];
    assert_eq!(
        rendered(&ids, cx),
        [third.as_str(), first.as_str(), second.as_str()]
    );
    release_moves(&rig);
    until(cx, "the first move lands", |cx| {
        settled(&rig, cx)
            && server_order(&rig, cx) == [third.as_str(), first.as_str(), second.as_str()]
    });
    assert_eq!(moves(&rig).len(), 1);
}

#[gpui::test]
fn the_queue_drag_grip_needs_two_movable_rows(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let first = served(&rig, cx)
        .first()
        .cloned()
        .expect("the demo queue's row");
    let cx = mount(&rig, cx);
    assert!(
        cx.debug_bounds(format!("queue-grip-{first}").leak())
            .is_none(),
        "one row has nowhere to go"
    );
    let at = lift(&first, cx);
    release(at, cx);
    assert!(
        rig.queue
            .read_with(cx, |queue, _| queue.drag.pressed.is_none())
    );
    let second = queue_more(&rig, "Then rerun the native gate", cx);
    frame(cx);
    assert!(
        cx.debug_bounds(format!("queue-grip-{first}").leak())
            .is_some()
    );
    assert!(
        cx.debug_bounds(format!("queue-grip-{second}").leak())
            .is_some()
    );
    assert!(moves(&rig).is_empty());
}

fn compact(rig: &Rig, harness: &str, cx: &mut VisualTestContext) {
    use minicode_connection::minicode_protocol::sessions::{QueueStatus, SessionStatus};
    rig.queue.update(cx, |queue, cx| {
        queue.source.status = SessionStatus::Running;
        queue.source.run_id = Some("compact".into());
        queue.source.session.busy = true;
        queue.source.session.queue_status = Some(QueueStatus::Active);
        queue.source.session.harness =
            minicode_connection::minicode_protocol::HarnessId::new(harness);
        queue.source.session.blocks.push(
            serde_json::from_value(json!({
                "id": "compact", "role": "user", "text": "/compact",
                "compaction": { "origin": "user" },
                "turn": { "runId": "compact", "state": "running" }
            }))
            .expect("a running compact block"),
        );
        cx.notify();
    });
    frame(cx);
}

fn drawn(selector: String, cx: &mut VisualTestContext) -> bool {
    let located = minicode_launch::testing::locate(
        cx,
        &minicode_ui::locator::Find::Id(selector.clone()),
        None,
    );
    located.is_some() || cx.debug_bounds(selector.leak()).is_some()
}

#[gpui::test]
fn a_standalone_compaction_offers_move_to_front_instead_of_steer(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [first, second, third] = three_rows(&rig, cx);
    let cx = mount(&rig, cx);
    rig.queue.update(cx, |queue, cx| {
        queue.source.session.busy = false;
        queue.source.session.queue_status = Some(QueueStatus::Paused);
        cx.notify();
    });
    frame(cx);
    assert!(!drawn(format!("steer-backend-{second}"), cx));
    rig.queue.update(cx, |queue, cx| {
        queue.source.session.busy = true;
        queue.source.session.queue_status = Some(QueueStatus::Active);
        cx.notify();
    });
    frame(cx);
    assert!(drawn(format!("steer-backend-{second}"), cx));
    compact(&rig, "codex", cx);
    for id in [&first, &second, &third] {
        assert!(
            !drawn(format!("steer-backend-{id}"), cx),
            "a compact run takes no steer, so {id} offers none"
        );
        assert!(drawn(format!("edit-backend-{id}"), cx));
        assert!(drawn(format!("remove-backend-{id}"), cx));
    }
    assert!(!drawn(format!("front-backend-{first}"), cx));
    assert!(drawn(format!("front-backend-{second}"), cx));
    let front = cx
        .debug_bounds(format!("front-backend-{third}").leak())
        .expect("Move to front on the last row");
    cx.simulate_click(front.center(), Modifiers::none());
    until(cx, "the machine moves the row to the front", |cx| {
        settled(&rig, cx)
            && server_order(&rig, cx) == [third.as_str(), first.as_str(), second.as_str()]
    });
    assert_eq!(
        moves(&rig)[0]["params"],
        json!({ "sessionId": SESSION, "queueId": third, "beforeQueueId": first })
    );
    assert!(rig.fixture.calls("sessions.queue.steer").is_empty());
    assert!(
        rig.queue
            .read_with(cx, |queue, _| queue.steering.is_empty())
    );
}

#[gpui::test]
fn move_to_front_cannot_jump_an_edited_message(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [_, second, third] = three_rows(&rig, cx);
    let cx = mount(&rig, cx);
    edit_in_composer(&rig, &second, cx);
    compact(&rig, "codex", cx);
    assert!(!drawn(format!("front-backend-{third}"), cx));
}

#[gpui::test]
fn a_marked_steer_during_compaction_offers_stop_and_send(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let [_, second, _] = three_rows(&rig, cx);
    let cx = mount(&rig, cx);
    compact(&rig, "claude", cx);
    rig.queue.update(cx, |queue, cx| {
        queue.source.session.queued_messages[1].follow_up =
            Some(minicode_connection::minicode_protocol::settings::FollowUpBehavior::Steer);
        cx.notify();
    });
    frame(cx);
    assert!(!drawn(format!("steer-backend-{second}"), cx));
    assert!(drawn(format!("front-backend-{second}"), cx));
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    let names: Vec<_> = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("queue tree")
        .controls()
        .into_iter()
        .map(|control| control.name)
        .collect();
    assert!(
        names.iter().any(|name| name == "Stop and send"),
        "{names:?}"
    );
    assert!(!names.iter().any(|name| name == "Force steer"), "{names:?}");
    let force = cx
        .debug_bounds(format!("force-backend-{second}").leak())
        .expect("Stop and send");
    cx.simulate_click(force.center(), Modifiers::none());
    until(cx, "the forced send reaches the machine", |_| {
        !rig.fixture.calls("sessions.queue.forceSteer").is_empty()
    });
    assert_eq!(
        rig.fixture.calls("sessions.queue.forceSteer")[0]["params"]["queueId"],
        second.as_str()
    );
}

fn tooltip_over(target: &'static str, cx: &mut VisualTestContext) -> Option<String> {
    let bounds = cx
        .debug_bounds(target)
        .unwrap_or_else(|| panic!("{target} is drawn"));
    cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    [
        "Stop the running turn and send this message next",
        "Queue position 1 of 1",
    ]
    .into_iter()
    .find(|text| {
        let selector: &'static str = format!("tooltip {text}").leak();
        cx.debug_bounds(selector).is_some()
    })
    .map(str::to_owned)
}

#[gpui::test]
fn force_steer_explains_itself_and_the_queue_position_stays_on_the_status(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = cx.add_window_view(|_, _| Host(rig.input.clone()));
    cx.run_until_parked();
    rig.queue.update(cx, |queue, cx| {
        queue.source.session.busy = true;
        queue.source.session.queue_status =
            Some(minicode_connection::minicode_protocol::sessions::QueueStatus::Active);
        queue.source.session.queued_messages[0].follow_up =
            Some(minicode_connection::minicode_protocol::settings::FollowUpBehavior::Steer);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        tooltip_over("force-backend-queued-demo", cx).as_deref(),
        Some("Stop the running turn and send this message next"),
        "hovering Force steer names what it does, not the row's queue position"
    );
    cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
    assert_eq!(
        tooltip_over("queue-state-queued-demo", cx).as_deref(),
        Some("Queue position 1 of 1")
    );
}

#[gpui::test]
fn a_one_line_queued_row_has_the_composers_round_ends(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let first = served(&rig, cx)
        .first()
        .cloned()
        .expect("the demo queue's row");
    let cx = mount(&rig, cx);
    let bounds = row(&first, cx);
    let radius = cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                (quad.bounds.size.height.0 / scale - f32::from(bounds.size.height)).abs() < 0.5
                    && (quad.bounds.origin.y.0 / scale - f32::from(bounds.top())).abs() < 0.5
            })
            .map(|quad| quad.corner_radii.top_left.0 / scale)
            .fold(0., f32::max)
    });
    assert!(
        radius >= f32::from(bounds.size.height) / 2.,
        "the row's {radius} pt corners leave flat ends on a {} pt row",
        f32::from(bounds.size.height)
    );
}
