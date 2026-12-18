use super::*;
use commands::Action;
use gpui::{
    AnyElement, AnyWindowHandle, Bounds, DispatchPhase, Div, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, Pixels, Stateful, Window, canvas, deferred, div, prelude::*, px,
};
use minicode_app_client::rules::follow_up::{QueueView, queued_steers, steering_queued};
use minicode_ui::reorder::Span;
use minicode_ui::reorder::drag::ListDrag;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

pub(super) const MOVE: &str = "move";
pub(super) const ROW_GAP: Pixels = px(6.);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Placing {
    pub id: String,
    pub before: Option<String>,
    pub receipt_revision: Option<u64>,
}

#[derive(Default)]
pub(super) struct QueueDrag {
    pub list: ListDrag<String>,
    pub pressed: Option<String>,
    pub placing: Option<Placing>,
    given: Vec<(String, Span)>,
    measured: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    escape: Option<Subscription>,
}

fn escape_cancels(window: AnyWindowHandle, cx: &mut Context<Queue>) -> Subscription {
    let queue = cx.weak_entity();
    cx.intercept_keystrokes(move |event, shown, cx| {
        if shown.window_handle() != window
            || event.keystroke.key != "escape"
            || event.keystroke.modifiers.modified()
        {
            return;
        }
        if queue
            .update(cx, |queue, cx| queue.escape_drag(cx))
            .unwrap_or(false)
        {
            cx.stop_propagation();
        }
    })
}

pub(super) fn placed(messages: &[QueuedMessage], placing: Option<&Placing>) -> Vec<QueuedMessage> {
    let mut placed = messages.to_vec();
    let Some(placing) = placing else {
        return placed;
    };
    let Some(from) = placed.iter().position(|message| message.id == placing.id) else {
        return placed;
    };
    let message = placed.remove(from);
    let to = match &placing.before {
        None => placed.len(),
        Some(before) => placed
            .iter()
            .position(|message| &message.id == before)
            .unwrap_or(from),
    };
    placed.insert(to, message);
    placed
}

impl Queue {
    pub(super) fn shown_messages(&self) -> Vec<QueuedMessage> {
        placed(
            &self.source.session.queued_messages,
            self.drag.placing.as_ref(),
        )
    }

    pub(super) fn steering_rows(&self) -> HashSet<String> {
        let session = &self.source.session;
        let ids: Vec<_> = session
            .queued_messages
            .iter()
            .map(|message| message.id.clone())
            .collect();
        let marked: Vec<_> = self
            .steering
            .iter()
            .cloned()
            .chain(queued_steers(&session.queued_messages, &session.harness))
            .collect();
        steering_queued(
            marked.iter().map(String::as_str),
            &QueueView {
                ids: &ids,
                running: session.busy,
                paused: session.queue_status == Some(QueueStatus::Paused),
            },
        )
    }

    fn movable(&self, id: &str, steering: &HashSet<String>) -> bool {
        (!steering.contains(id) || is_compacting_session(&self.source))
            && !self.forcing.contains(id)
            && !self.pending.contains(id)
            && !self.uncertain_message(id)
            && self.edit.as_ref().is_none_or(|edit| edit.message.id != id)
    }

    fn runs(&self) -> Vec<Vec<String>> {
        let steering = self.steering_rows();
        let mut runs: Vec<Vec<String>> = vec![Vec::new()];
        for message in self.shown_messages() {
            if !message.agent_messages.is_empty() {
                continue;
            }
            if self.movable(&message.id, &steering) {
                runs.last_mut().expect("an open run").push(message.id);
            } else if runs.last().is_some_and(|run| !run.is_empty()) {
                runs.push(Vec::new());
            }
        }
        runs.retain(|run| run.len() >= 2);
        runs
    }

    fn run_of(&self, id: &str, cx: &App) -> Vec<String> {
        if !self.online(cx) {
            return Vec::new();
        }
        self.runs()
            .into_iter()
            .find(|run| run.iter().any(|own| own == id))
            .unwrap_or_default()
    }

    pub(super) fn front_button(
        &self,
        id: &str,
        ids: &[String],
        steering: &HashSet<String>,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let front = ids.first().filter(|first| *first != id)?.clone();
        let held = self.source.session.editing_queued_message_id.as_deref();
        let index = ids.iter().position(|row| row == id)?;
        if ids[..=index]
            .iter()
            .any(|row| held == Some(row.as_str()) || !self.movable(row, steering))
        {
            return None;
        }
        let moved = id.to_owned();
        let blocked = !self.can_move(cx) || !self.forcing.is_empty();
        Some(
            super::view::queue_button(
                format!("front-backend-{id}"),
                "Move to front",
                None,
                false,
                blocked,
                cx,
            )
            .on_click(cx.listener(move |queue, _, window, cx| {
                let action = Action::Move {
                    id: moved.clone(),
                    before: Some(front.clone()),
                };
                queue.act(action, window.window_handle(), cx)
            })),
        )
    }

    pub(super) fn draggable(&self, cx: &App) -> Vec<String> {
        if !self.online(cx) {
            return Vec::new();
        }
        self.runs().into_iter().flatten().collect()
    }

    fn drag_rows(&self, id: &str, cx: &App) -> Vec<(String, Span)> {
        let measured = self.drag.measured.borrow();
        self.run_of(id, cx)
            .into_iter()
            .filter_map(|id| {
                let bounds = measured.get(&id)?;
                let span = Span {
                    top: f32::from(bounds.top()),
                    bottom: f32::from(bounds.bottom() + ROW_GAP),
                };
                Some((id, span))
            })
            .collect()
    }

    pub(super) fn press_row(
        &mut self,
        id: &str,
        y: Pixels,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let rows = self.drag_rows(id, cx);
        if !rows.iter().any(|(own, _)| own == id) {
            return;
        }
        self.drag.list.press(id.to_owned(), y, &rows);
        self.drag.given = rows;
        self.drag.pressed = Some(id.to_owned());
        self.drag.escape = Some(escape_cancels(window, cx));
        cx.notify();
    }

    fn end_press(&mut self) -> Option<String> {
        self.drag.escape = None;
        self.drag.pressed.take()
    }

    fn retarget_drag(&mut self, cx: &App) {
        let Some(pressed) = self.drag.pressed.clone() else {
            return;
        };
        let rows = self.drag_rows(&pressed, cx);
        if rows == self.drag.given {
            return;
        }
        self.drag.list.retarget(&rows);
        if !rows.iter().any(|(id, _)| *id == pressed) {
            self.end_press();
        }
        self.drag.given = rows;
    }

    fn drag_moved(&mut self, y: Pixels, cx: &mut Context<Self>) {
        if self.drag.pressed.is_none() {
            return;
        }
        self.retarget_drag(cx);
        let now = cx.background_executor().now();
        if self.drag.pressed.is_none() || self.drag.list.moved(y, now) {
            cx.notify();
        }
    }

    pub(super) fn drag_released(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        if self.drag.pressed.is_none() {
            return;
        }
        self.retarget_drag(cx);
        let now = cx.background_executor().now();
        if self.end_press().is_none() {
            cx.notify();
            return;
        }
        if !self.can_move(cx) {
            self.drag.list.cancel(now);
            cx.notify();
            return;
        }
        if let Some(drop) = self.drag.list.release(now) {
            self.act(
                Action::Move {
                    id: drop.key,
                    before: drop.before,
                },
                window,
                cx,
            );
        }
        cx.notify();
    }

    fn can_move(&self, cx: &App) -> bool {
        self.online(cx) && !self.pending.contains(MOVE) && !self.uncertain.contains_key(MOVE)
    }

    pub(super) fn cancel_drag(&mut self, cx: &App) -> bool {
        if self.end_press().is_none() {
            return false;
        }
        self.drag.list.cancel(cx.background_executor().now());
        true
    }

    fn escape_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let lifted = self.drag.list.lifted().is_some();
        if self.cancel_drag(cx) {
            cx.notify();
        }
        lifted
    }

    pub(super) fn placed_at(&mut self, revision: u64) {
        if let Some(placing) = self.drag.placing.as_mut() {
            placing.receipt_revision = Some(revision);
        }
        self.settle_placing();
    }

    fn settle_placing(&mut self) -> bool {
        let reached = self.drag.placing.as_ref().is_some_and(|placing| {
            placing
                .receipt_revision
                .is_some_and(|revision| self.source.revision >= revision)
        });
        if reached {
            self.drag.placing = None;
        }
        reached
    }

    pub(super) fn follow_drag(&mut self, cx: &App) -> bool {
        let settled = self.settle_placing();
        let left = self.drag.pressed.as_ref().is_some_and(|pressed| {
            !self
                .runs()
                .iter()
                .any(|run| run.iter().any(|own| own == pressed))
        });
        let cancelled = left && self.cancel_drag(cx);
        settled || cancelled
    }

    pub(super) fn settle_drag(&mut self, cx: &App) -> Instant {
        let now = cx.background_executor().now();
        if minicode_ui::motion::still(cx).is_some() {
            self.drag.list.land();
        }
        self.drag.list.settle(now);
        now
    }

    pub(super) fn drag_unit(
        &self,
        id: &str,
        unit: impl IntoElement,
        now: Instant,
        window: &mut Window,
    ) -> AnyElement {
        let key = id.to_owned();
        let lifted = self.drag.list.lifted() == Some(&key);
        let shift = if lifted {
            self.drag.list.held().unwrap_or(px(0.))
        } else {
            self.drag.list.offset(&key, now)
        };
        if self.drag.list.moving(&key, now) {
            window.request_animation_frame();
        }
        let shifted = div().relative().top(shift).child(unit);
        let shifted = if lifted {
            deferred(shifted.child(minicode_ui::reorder::grabbing_cursor()))
                .with_priority(1)
                .into_any_element()
        } else {
            shifted.into_any_element()
        };
        let measured = self.drag.measured.clone();
        div()
            .relative()
            .child(shifted)
            .child(
                canvas(
                    move |bounds, _, _| {
                        measured.borrow_mut().insert(key, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    pub(super) fn drag_listeners(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.drag.pressed.as_ref()?;
        let queue = cx.entity().downgrade();
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = queue.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let handle = window.window_handle();
                        let _ = moved.update(cx, |queue, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                queue.drag_moved(event.position.y, cx);
                            } else {
                                queue.drag_released(handle, cx);
                            }
                        });
                    });
                    let released = queue.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                            return;
                        }
                        let handle = window.window_handle();
                        let _ = released.update(cx, |queue, cx| queue.drag_released(handle, cx));
                    });
                },
            )
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }
}

pub(super) fn grip(id: &str, lifted: bool, look: &minicode_theme::Theme) -> Stateful<Div> {
    let selector = format!("queue-grip-{id}");
    let dot = || div().size(px(2.)).rounded_full().bg(look.text_faint);
    div()
        .id(selector.clone())
        .debug_selector(move || selector.clone())
        .absolute()
        .left(px(3.))
        .top_0()
        .bottom_0()
        .w(px(6.))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(2.))
        .cursor_grab()
        .opacity(if lifted { 1. } else { 0. })
        .group_hover("backend-queued", |style| style.opacity(1.))
        .children((0..3).map(|_| div().flex().gap(px(1.)).child(dot()).child(dot())))
}
