use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, EntityId, FollowMode, ListOffset, ListState, Pixels, Window, px};

use crate::motion::{self, CubicBezier};

pub const GLIDE: Duration = Duration::from_millis(300);
pub const GLIDE_EASE: CubicBezier = CubicBezier::new(0.2, 0.8, 0.2, 1.);
const LANDED: Pixels = px(0.5);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GlideTarget {
    Row { row: usize, inset: Pixels },
    End,
}

struct Run {
    state: ListState,
    target: GlideTarget,
    view: EntityId,
    start: Instant,
    eased: f32,
}

#[derive(Default)]
struct Slot {
    run: Option<Run>,
    frame_pending: bool,
}

#[derive(Clone, Default)]
pub struct Glide(Rc<RefCell<Slot>>);

impl Glide {
    pub fn start(
        &self,
        state: &ListState,
        target: GlideTarget,
        view: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let viewport = state.viewport_bounds().size.height;
        if motion::still(cx).is_some() || viewport <= Pixels::ZERO {
            self.stop();
            jump(state, target, view, window);
            return;
        }
        approach(state, target, viewport);
        let mut slot = self.0.borrow_mut();
        slot.run = Some(Run {
            state: state.clone(),
            target,
            view,
            start: cx.background_executor().now(),
            eased: 0.,
        });
        if !slot.frame_pending {
            slot.frame_pending = true;
            drop(slot);
            self.next_frame(window);
        }
    }

    pub fn stop(&self) {
        self.0.borrow_mut().run = None;
    }

    pub fn is_running(&self) -> bool {
        self.0.borrow().run.is_some()
    }

    fn next_frame(&self, window: &mut Window) {
        let glide = self.clone();
        window.on_next_frame(move |window, cx| glide.frame(window, cx));
    }

    fn frame(&self, window: &mut Window, cx: &mut App) {
        let mut slot = self.0.borrow_mut();
        let Some(run) = slot.run.as_mut() else {
            slot.frame_pending = false;
            return;
        };
        if run.state.is_scrollbar_dragging() {
            slot.run = None;
            slot.frame_pending = false;
            return;
        }
        cx.notify(run.view);
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(run.start);
        let distance = distance(&run.state, run.target);
        let over = elapsed >= GLIDE;
        match (over, run.target) {
            (false, _) => {
                let eased = GLIDE_EASE.at(elapsed.as_secs_f32() / GLIDE.as_secs_f32());
                let share = (eased - run.eased) / (1. - run.eased);
                run.state.scroll_by(distance * share);
                run.eased = eased;
            }
            (true, GlideTarget::End) => run.state.set_follow_mode(FollowMode::Tail),
            (true, GlideTarget::Row { .. }) => run.state.scroll_by(distance),
        }
        let landed = over && (run.target == GlideTarget::End || distance.abs() < LANDED);
        if !landed {
            drop(slot);
            self.next_frame(window);
            return;
        }
        slot.run = None;
        slot.frame_pending = false;
    }
}

fn scrolled(state: &ListState) -> Pixels {
    -state.scroll_px_offset_for_scrollbar().y
}

fn top_of_row(state: &ListState, row: usize) -> Pixels {
    let here = state.logical_scroll_top();
    state.scroll_to(ListOffset {
        item_ix: row,
        offset_in_item: px(0.),
    });
    let top = scrolled(state);
    state.scroll_to(here);
    top
}

fn within_range(state: &ListState, distance: Pixels) -> Pixels {
    let here = scrolled(state);
    let end = state.max_offset_for_scrollbar().y.max(Pixels::ZERO);
    (here + distance).clamp(Pixels::ZERO, end) - here
}

fn distance(state: &ListState, target: GlideTarget) -> Pixels {
    match target {
        GlideTarget::Row { row, inset } => {
            within_range(state, top_of_row(state, row) - inset - scrolled(state))
        }
        GlideTarget::End => state.max_offset_for_scrollbar().y - scrolled(state),
    }
}

fn approach(state: &ListState, target: GlideTarget, viewport: Pixels) {
    match target {
        GlideTarget::Row { row, inset } if row < state.logical_scroll_top().item_ix => {
            let below_row = scrolled(state) - top_of_row(state, row);
            state.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: below_row.min(viewport - inset).max(Pixels::ZERO),
            });
        }
        GlideTarget::Row { row, inset } => {
            if distance(state, target) > viewport {
                state.scroll_to(ListOffset {
                    item_ix: row,
                    offset_in_item: px(0.),
                });
                state.scroll_by(-(inset + viewport));
            }
        }
        GlideTarget::End => {
            if distance(state, target) > viewport {
                state.scroll_to_end();
                state.scroll_by(-viewport);
            }
        }
    }
}

fn jump(state: &ListState, target: GlideTarget, view: EntityId, window: &mut Window) {
    match target {
        GlideTarget::Row { row, inset } => {
            state.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
            if inset <= Pixels::ZERO {
                return;
            }
            let state = state.clone();
            after_the_next_layout(window, move |cx| {
                if state.bounds_for_item(row).is_some() {
                    state.scroll_by(-inset);
                    cx.notify(view);
                }
            });
        }
        GlideTarget::End => state.set_follow_mode(FollowMode::Tail),
    }
}

fn after_the_next_layout(window: &mut Window, then: impl FnOnce(&mut App) + 'static) {
    window.on_next_frame(move |window, _| window.on_next_frame(move |_, cx| then(cx)));
}
