use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui::{App, ElementId, Window};

use super::OrbState;

pub const STATUS_HOLD: Duration = Duration::from_millis(750);

struct Held<T> {
    shown: T,
    state: OrbState,
    since: Instant,
    wake_pending: bool,
    generation: u64,
}

impl<T: Clone + PartialEq> Held<T> {
    fn accept(&mut self, state: OrbState, value: T, now: Instant, clear_done: bool) -> bool {
        let urgent = matches!(
            state,
            OrbState::Attention | OrbState::Question | OrbState::Limit | OrbState::Error
        ) || (state == OrbState::Done && self.state != OrbState::Done)
            || (clear_done && self.state == OrbState::Done && state == OrbState::Idle);
        if !urgent && now.duration_since(self.since) < STATUS_HOLD {
            return false;
        }
        if self.shown != value || self.state != state {
            self.shown = value;
            self.state = state;
            self.since = now;
        }
        true
    }
}

pub fn status<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    state: OrbState,
    value: T,
    window: &mut Window,
    cx: &mut App,
) -> T {
    held_status(id, state, value, false, window, cx)
}

pub fn status_clearing_done<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    state: OrbState,
    value: T,
    window: &mut Window,
    cx: &mut App,
) -> T {
    held_status(id, state, value, true, window, cx)
}

fn held_status<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    state: OrbState,
    value: T,
    clear_done: bool,
    window: &mut Window,
    cx: &mut App,
) -> T {
    let now = cx.background_executor().now();
    let held = window.use_keyed_state(id, cx, |_, _| {
        RefCell::new(Held {
            shown: value.clone(),
            state,
            since: now,
            wake_pending: false,
            generation: 0,
        })
    });
    let held_value = held.read(cx);
    let mut held_ref = held_value.borrow_mut();
    if held_ref.accept(state, value.clone(), now, clear_done) {
        held_ref.wake_pending = false;
        held_ref.generation += 1;
    } else if (held_ref.shown != value || held_ref.state != state) && !held_ref.wake_pending {
        held_ref.wake_pending = true;
        held_ref.generation += 1;
        let generation = held_ref.generation;
        let wait = STATUS_HOLD - now.duration_since(held_ref.since);
        let timer = cx.background_executor().timer(wait);
        let held = held.clone();
        window
            .spawn(cx, async move |cx| {
                timer.await;
                cx.update(|window, cx| {
                    let held = held.read(cx).borrow();
                    if held.wake_pending && held.generation == generation {
                        window.refresh();
                    }
                })
                .ok();
            })
            .detach();
    } else if held_ref.shown == value && held_ref.state == state && held_ref.wake_pending {
        held_ref.wake_pending = false;
        held_ref.generation += 1;
    }
    held_ref.shown.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{Context, ParentElement, Render, TestAppContext, div};

    struct Fixture {
        incoming: Rc<Cell<OrbState>>,
        shown: Rc<Cell<OrbState>>,
        renders: Rc<Cell<usize>>,
    }

    impl Render for Fixture {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> impl gpui::IntoElement {
            self.renders.set(self.renders.get() + 1);
            let incoming = self.incoming.get();
            self.shown
                .set(status("held-test", incoming, incoming, window, cx));
            div().child("status")
        }
    }

    #[gpui::test]
    fn a_settled_status_hold_has_no_pending_redraw(cx: &mut TestAppContext) {
        let incoming = Rc::new(Cell::new(OrbState::Working));
        let shown = Rc::new(Cell::new(OrbState::Idle));
        let renders = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Fixture {
            incoming: incoming.clone(),
            shown: shown.clone(),
            renders: renders.clone(),
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        incoming.set(OrbState::Background);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(shown.get(), OrbState::Working);
        cx.executor().advance_clock(STATUS_HOLD);
        cx.run_until_parked();
        assert_eq!(shown.get(), OrbState::Background);
        let settled = renders.get();
        cx.executor().advance_clock(STATUS_HOLD * 2);
        cx.run_until_parked();
        assert_eq!(renders.get(), settled);
    }

    #[test]
    fn the_750ms_orb_morph_hold_skips_statuses_that_came_and_went() {
        let now = Instant::now();
        let mut held = Held {
            shown: "A",
            state: OrbState::Working,
            since: now,
            wake_pending: false,
            generation: 0,
        };
        for (ms, value) in [(100, "B"), (300, "A"), (500, "C")] {
            assert!(!held.accept(
                OrbState::Working,
                value,
                now + Duration::from_millis(ms),
                false
            ));
            assert_eq!(held.shown, "A");
        }
        assert!(held.accept(OrbState::Working, "C", now + STATUS_HOLD, false));
        assert_eq!(held.shown, "C");
        assert!(!held.wake_pending);
    }

    #[test]
    fn approval_and_first_done_bypass_the_750ms_hold() {
        let now = Instant::now();
        let mut held = Held {
            shown: "Working",
            state: OrbState::Working,
            since: now,
            wake_pending: false,
            generation: 0,
        };
        assert!(held.accept(
            OrbState::Attention,
            "Approval",
            now + Duration::from_millis(20),
            false
        ));
        assert_eq!(held.shown, "Approval");
        assert!(held.accept(
            OrbState::Done,
            "Done",
            now + Duration::from_millis(30),
            false
        ));
        assert_eq!(held.state, OrbState::Done);
    }

    #[test]
    fn a_seen_tab_clears_done_immediately_but_other_transitions_keep_the_hold() {
        let now = Instant::now();
        let mut held = Held {
            shown: OrbState::Done,
            state: OrbState::Done,
            since: now,
            wake_pending: false,
            generation: 0,
        };
        let soon = now + Duration::from_millis(10);
        assert!(!held.accept(OrbState::Idle, OrbState::Idle, soon, false));
        assert!(held.accept(OrbState::Idle, OrbState::Idle, soon, true));
        assert_eq!(held.shown, OrbState::Idle);
        assert!(!held.accept(
            OrbState::Working,
            OrbState::Working,
            soon + Duration::from_millis(10),
            true
        ));
        assert_eq!(held.shown, OrbState::Idle);
    }
}
