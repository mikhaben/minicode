use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Bounds, BoxShadow, DispatchPhase, EntityId, Hsla, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, RenderOnce, Role,
    SharedString, Styled, Window, canvas, div, linear_color_stop, linear_gradient, prelude::*, px,
    relative,
};

use crate::a11y::Named;
use crate::focus::{ButtonFocus, TracksButton};
use crate::motion::still;
use crate::reorder::{GLIDE, REORDER_EASE};

pub const EFFORT_RAIL: &str = "composer-effort-rail";
pub const EFFORT_THUMB: &str = "composer-effort-thumb";
pub const EFFORT_FILL: &str = "composer-effort-fill";
const RAIL_HEIGHT: f32 = 32.;
const BORDER: f32 = 1.;
const INNER: f32 = RAIL_HEIGHT - 2. * BORDER;
const INSET: f32 = INNER / 2.;
const DOT: f32 = 4.;
const THUMB: f32 = 24.;
const GLOW_ANGLE: f32 = 90.;

#[derive(Clone, Debug, PartialEq)]
pub struct EffortRailLook {
    pub start: Hsla,
    pub end: Hsla,
    pub thumb: Hsla,
    pub reached: Hsla,
    pub ahead: Hsla,
    pub track: Hsla,
    pub border: Hsla,
    pub ring: Hsla,
    pub shadow: Vec<BoxShadow>,
}

pub fn level_at(x: Pixels, track: Bounds<Pixels>, levels: usize) -> usize {
    if levels < 2 {
        return 0;
    }
    let travel = (track.size.width - px(2. * INSET)).max(px(1.));
    let along = ((x - track.left() - px(INSET)) / travel).clamp(0., 1.);
    (along * (levels - 1) as f32).round() as usize
}

type Change = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(Clone, Copy)]
struct Glide {
    from: f32,
    to: f32,
    started: Instant,
}

impl Glide {
    fn at(self, now: Instant) -> f32 {
        let progress =
            now.saturating_duration_since(self.started).as_secs_f32() / GLIDE.as_secs_f32();
        if progress >= 1. {
            return self.to;
        }
        self.from + (self.to - self.from) * REORDER_EASE.at(progress)
    }
}

#[derive(Clone, Copy)]
struct Picked {
    level: usize,
    over: usize,
}

#[derive(Clone)]
struct RailState {
    focus: ButtonFocus,
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
    dragging: Rc<Cell<bool>>,
    glide: Rc<Cell<Option<Glide>>>,
    picked: Rc<Cell<Option<Picked>>>,
    sent: Rc<Cell<usize>>,
}

impl RailState {
    fn show(&self, level: usize, over: usize, owner: EntityId, cx: &mut App) {
        if self.picked.get().map(|picked| picked.level) != Some(level) {
            self.picked.set(Some(Picked { level, over }));
            cx.notify(owner);
        }
    }

    fn send(&self, change: &Change, window: &mut Window, cx: &mut App) {
        let Some(picked) = self.picked.get() else {
            return;
        };
        if picked.level != self.sent.get() {
            self.sent.set(picked.level);
            change(picked.level, window, cx);
        }
    }
}

#[derive(IntoElement)]
pub struct EffortRail {
    levels: usize,
    index: usize,
    label: SharedString,
    look: EffortRailLook,
    on_change: Change,
}

impl EffortRail {
    pub fn new(
        levels: usize,
        index: usize,
        label: impl Into<SharedString>,
        look: EffortRailLook,
        on_change: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            levels,
            index: index.min(levels.saturating_sub(1)),
            label: label.into(),
            look,
            on_change: Rc::new(on_change),
        }
    }
}

impl RenderOnce for EffortRail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window
            .use_keyed_state(EFFORT_RAIL, cx, |_, cx| RailState {
                focus: ButtonFocus::new(cx),
                track: Rc::new(Cell::new(None)),
                dragging: Rc::new(Cell::new(false)),
                glide: Rc::new(Cell::new(None)),
                picked: Rc::new(Cell::new(None)),
                sent: Rc::new(Cell::new(0)),
            })
            .read(cx)
            .clone();
        let look = self.look;
        let (levels, index) = (self.levels, self.index);
        let owner = window.current_view();
        let shown = match state.picked.get() {
            Some(picked) if state.dragging.get() || picked.over == index => picked.level,
            _ => {
                state.picked.set(None);
                state.sent.set(index);
                index
            }
        };
        let target = if levels > 1 {
            shown as f32 / (levels - 1) as f32
        } else {
            0.
        };
        let now = cx.background_executor().now();
        let glide = match state.glide.get() {
            Some(glide) if still(cx).is_none() && glide.to == target => glide,
            Some(glide) if still(cx).is_none() => Glide {
                from: glide.at(now),
                to: target,
                started: now,
            },
            _ => Glide {
                from: target,
                to: target,
                started: now,
            },
        };
        state.glide.set(Some(glide));
        let at = glide.at(now);
        if at != target {
            crate::redraw::repaint_next_frame(window);
        }
        let ring = state
            .focus
            .is_focus_visible(window)
            .then(|| crate::focus::ring(px(THUMB / 2.), px(2.), look.ring));
        let probe = {
            let state = state.clone();
            let change = self.on_change.clone();
            canvas(
                {
                    let slot = state.track.clone();
                    move |bounds, _, _| slot.set(Some(bounds))
                },
                move |bounds, _, window, _| {
                    if !state.dragging.get() {
                        return;
                    }
                    let held = state.clone();
                    let moved = change.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble || !held.dragging.get() {
                            return;
                        }
                        if event.pressed_button != Some(MouseButton::Left) {
                            held.dragging.set(false);
                            held.send(&moved, window, cx);
                            return;
                        }
                        held.show(level_at(event.position.x, bounds, levels), index, owner, cx);
                    });
                    let released = state.clone();
                    let change = change.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && released.dragging.get() {
                            released.dragging.set(false);
                            released.send(&change, window, cx);
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
        };
        let dots = (0..levels).map(|level| {
            let spot = if levels > 1 {
                level as f32 / (levels - 1) as f32
            } else {
                0.
            };
            div()
                .absolute()
                .top(px((INNER - DOT) / 2.))
                .left(relative(spot))
                .ml(px(-DOT / 2.))
                .size(px(DOT))
                .rounded_full()
                .bg(if spot <= at + f32::EPSILON {
                    look.reached
                } else {
                    look.ahead
                })
        });
        let travel = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(INSET))
            .right(px(INSET))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(relative(at))
                    .child(
                        div()
                            .debug_selector(|| EFFORT_FILL.to_owned())
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(-INSET))
                            .right(px(-INSET))
                            .rounded_full()
                            .bg(linear_gradient(
                                GLOW_ANGLE,
                                linear_color_stop(look.start, 0.),
                                linear_color_stop(look.end, 1.),
                            )),
                    ),
            )
            .children(dots)
            .child(
                div()
                    .debug_selector(|| EFFORT_THUMB.to_owned())
                    .absolute()
                    .top(px((INNER - THUMB) / 2.))
                    .left(relative(at))
                    .ml(px(-THUMB / 2.))
                    .size(px(THUMB))
                    .rounded_full()
                    .bg(look.thumb)
                    .shadow(look.shadow.clone())
                    .children(ring),
            );
        let change = self.on_change.clone();
        let keys = self.on_change;
        let pressed = state.clone();
        let stepped = state.clone();
        let focus = state.focus.clone();
        div()
            .id(EFFORT_RAIL)
            .debug_selector(|| EFFORT_RAIL.to_owned())
            .named(Role::Slider, self.label)
            .track_div_stop(&state.focus)
            .relative()
            .h(px(RAIL_HEIGHT))
            .w_full()
            .rounded_full()
            .bg(look.track)
            .border(px(BORDER))
            .border_color(look.border)
            .cursor_pointer()
            .child(probe)
            .child(travel)
            .on_mouse_down(
                MouseButton::Left,
                move |event: &MouseDownEvent, window, cx| {
                    focus.focus(window, cx);
                    let Some(bounds) = pressed.track.get() else {
                        return;
                    };
                    pressed.dragging.set(true);
                    pressed.show(level_at(event.position.x, bounds, levels), index, owner, cx);
                    pressed.send(&change, window, cx);
                    cx.stop_propagation();
                },
            )
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let next = match event.keystroke.key.as_str() {
                    "left" | "down" => shown.checked_sub(1),
                    "right" | "up" => (shown + 1 < levels).then_some(shown + 1),
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(next) = next {
                    stepped.show(next, index, owner, cx);
                    stepped.send(&keys, window, cx);
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn a_press_picks_the_nearest_dot_between_the_rails_rounded_ends() {
        let track = Bounds::new(point(px(100.), px(0.)), size(px(232.), px(32.)));
        assert_eq!(level_at(px(100.), track, 5), 0);
        assert_eq!(level_at(px(116.), track, 5), 0);
        assert_eq!(level_at(px(216.), track, 5), 2);
        assert_eq!(level_at(px(316.), track, 5), 4);
        assert_eq!(level_at(px(400.), track, 5), 4);
        assert_eq!(level_at(px(200.), track, 1), 0);
    }
}
