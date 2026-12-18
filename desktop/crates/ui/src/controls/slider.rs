use crate::type_scale::{PX_12, PX_13, TextStep, TypeScaled};
use std::cell::Cell;
use std::ops::RangeInclusive;
use std::rc::Rc;

use gpui::{
    App, Bounds, BoxShadow, DispatchPhase, ElementId, FocusHandle, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, RenderOnce, Role, SharedString, Styled, Window, canvas, div,
    prelude::FluentBuilder, px, relative,
};
use minicode_theme::{MiniTokens, OPACITY, Theme};

use crate::a11y::Named;
use crate::focus;
use crate::locator::{Target, locator};
use crate::text::tabular_nums;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderTicks {
    pub size: Pixels,
    pub reached: Hsla,
    pub ahead: Hsla,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SliderLook {
    pub width: Option<Pixels>,
    pub gap: Pixels,
    pub track_height: Pixels,
    pub track: Hsla,
    pub fill: Option<Hsla>,
    pub ticks: Option<SliderTicks>,
    pub thumb: Pixels,
    pub thumb_fill: Hsla,
    pub thumb_border: Option<Hsla>,
    pub thumb_shadow: Vec<BoxShadow>,
    pub value_width: Pixels,
    pub value_size: TextStep,
    pub value_ink: Hsla,
    pub ring: Hsla,
}

impl SliderLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            width: Some(px(224.)),
            gap: px(12.),
            track_height: px(4.),
            track: theme.fill_strong,
            fill: None,
            ticks: None,
            thumb: px(12.),
            thumb_fill: theme.text,
            thumb_border: None,
            thumb_shadow: Vec::new(),
            value_width: px(40.),
            value_size: PX_12,
            value_ink: theme.text,
            ring: theme.accent,
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            width: Some(px(224.)),
            gap: px(12.),
            track_height: px(4.),
            track: tokens.sunk2,
            fill: None,
            ticks: None,
            thumb: px(18.),
            thumb_fill: tokens.ink,
            thumb_border: None,
            thumb_shadow: tokens.shadow_knob.clone(),
            value_width: px(40.),
            value_size: PX_13,
            value_ink: tokens.ink2,
            ring: tokens.accent,
        }
    }
}

pub fn step_value(value: f32, range: &RangeInclusive<f32>, step: f32, steps: i32) -> f32 {
    let (min, max) = (*range.start(), *range.end());
    let snapped = ((value - min) / step).round() as i32 + steps;
    (min + snapped as f32 * step).clamp(min, max)
}

pub fn slide_value(fraction: f32, range: &RangeInclusive<f32>, step: f32) -> f32 {
    let (min, max) = (*range.start(), *range.end());
    step_value(min + fraction.clamp(0., 1.) * (max - min), range, step, 0)
}

type ChangeHandler = Rc<dyn Fn(f32, &mut Window, &mut App)>;

#[derive(Clone)]
struct SliderState {
    focus: FocusHandle,
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
    dragging: Rc<Cell<bool>>,
}

#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    label: SharedString,
    range: RangeInclusive<f32>,
    step: f32,
    value: f32,
    display: Option<SharedString>,
    disabled: bool,
    look: SliderLook,
    on_change: Option<ChangeHandler>,
}

impl Slider {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        range: RangeInclusive<f32>,
        step: f32,
        value: f32,
        look: SliderLook,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            range,
            step,
            value,
            display: None,
            disabled: false,
            look,
            on_change: None,
        }
    }

    pub fn display(mut self, display: impl Into<SharedString>) -> Self {
        self.display = Some(display.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

fn fraction_at(
    x: Pixels,
    track: Bounds<Pixels>,
    thumb: Pixels,
    range: &RangeInclusive<f32>,
    step: f32,
) -> f32 {
    let travel = (track.size.width - thumb).max(px(1.));
    let along = (x - track.left() - thumb / 2.).clamp(px(0.), travel);
    slide_value(along / travel, range, step)
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| SliderState {
                focus: cx.focus_handle().tab_stop(true),
                track: Rc::new(Cell::new(None)),
                dragging: Rc::new(Cell::new(false)),
            })
            .read(cx)
            .clone();
        let look = self.look;
        let (min, max) = (*self.range.start(), *self.range.end());
        let fraction = if max > min {
            ((self.value - min) / (max - min)).clamp(0., 1.)
        } else {
            0.
        };
        let ring = focus::is_focus_visible(&state.focus, window)
            .then(|| focus::ring(look.thumb / 2., px(2.), look.ring));
        let active = self.on_change.clone().filter(|_| !self.disabled);
        let thumb = look.thumb;
        let probe = {
            let slot = state.track.clone();
            let dragging = state.dragging.clone();
            let change = active.clone();
            let range = self.range.clone();
            let step = self.step;
            let value = self.value;
            canvas(
                move |bounds, _, _| slot.set(Some(bounds)),
                move |bounds, _, window, _| {
                    let Some(change) = change.clone() else {
                        return;
                    };
                    if !dragging.get() {
                        return;
                    }
                    let moving = dragging.clone();
                    let range = range.clone();
                    let last = Rc::new(Cell::new(value));
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble || !moving.get() {
                            return;
                        }
                        let next = fraction_at(event.position.x, bounds, thumb, &range, step);
                        if next != last.get() {
                            last.set(next);
                            change(next, window, cx);
                        }
                    });
                    let released = dragging.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                        if phase == DispatchPhase::Capture {
                            released.set(false);
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
        };
        let track = div()
            .id(self.id.clone())
            .debug_selector(|| format!("{}-track", self.id))
            .named(Role::Slider, self.label.clone())
            .track_focus(&state.focus)
            .relative()
            .children(locator(
                cx,
                if self.disabled {
                    Target::Surface
                } else {
                    Target::Press
                },
                Some(self.id.to_string().into()),
                self.label.clone(),
            ))
            .min_w_0()
            .flex_1()
            .h(thumb)
            .flex()
            .items_center()
            .child(probe)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(look.track_height)
                    .rounded_full()
                    .bg(look.track)
                    .when_some(look.fill, |track, fill| {
                        track.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .h_full()
                                .w(relative(fraction))
                                .map(|filled| {
                                    if fraction >= 1. {
                                        filled.rounded_full()
                                    } else {
                                        filled.rounded_l(look.track_height / 2.)
                                    }
                                })
                                .bg(fill),
                        )
                    }),
            )
            .when_some(look.ticks, |track, ticks| {
                let stops = if self.step > 0. && max > min {
                    ((max - min) / self.step).round() as usize
                } else {
                    0
                };
                let reached = (fraction * stops as f32).round() as usize;
                track.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(thumb / 2.)
                        .right(thumb / 2.)
                        .children((0..=stops).map(|stop| {
                            let at = if stops == 0 {
                                0.
                            } else {
                                stop as f32 / stops as f32
                            };
                            div()
                                .absolute()
                                .top((thumb - ticks.size) / 2.)
                                .left(relative(at))
                                .ml(-ticks.size / 2.)
                                .size(ticks.size)
                                .rounded_full()
                                .bg(if stop <= reached {
                                    ticks.reached
                                } else {
                                    ticks.ahead
                                })
                        })),
                )
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(fraction))
                    .ml(-thumb / 2. + thumb * (0.5 - fraction))
                    .size(thumb)
                    .rounded_full()
                    .shadow(look.thumb_shadow)
                    .bg(look.thumb_fill)
                    .when_some(look.thumb_border, |thumb, line| {
                        thumb.border_1().border_color(line)
                    })
                    .children(ring),
            )
            .when_some(active, |track, change| {
                let keys = change.clone();
                let range = self.range.clone();
                let keys_range = self.range.clone();
                let step = self.step;
                let value = self.value;
                let slot = state.track.clone();
                let dragging = state.dragging.clone();
                let focus = state.focus.clone();
                track
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        move |event: &MouseDownEvent, window, cx| {
                            window.focus(&focus, cx);
                            let Some(bounds) = slot.get() else {
                                return;
                            };
                            dragging.set(true);
                            let next = fraction_at(event.position.x, bounds, thumb, &range, step);
                            if next != value {
                                change(next, window, cx);
                            }
                            cx.stop_propagation();
                        },
                    )
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        let steps = match event.keystroke.key.as_str() {
                            "left" | "down" => -1,
                            "right" | "up" => 1,
                            _ => return,
                        };
                        cx.stop_propagation();
                        let next = step_value(value, &keys_range, step, steps);
                        if next != value {
                            keys(next, window, cx);
                        }
                    })
            });
        div()
            .map(|slider| match look.width {
                Some(width) => slider.w(width).max_w_full(),
                None => slider.w_full(),
            })
            .flex()
            .items_center()
            .gap(look.gap)
            .when(self.disabled, |slider| slider.opacity(OPACITY.disabled))
            .child(track)
            .when_some(self.display, |slider, display| {
                slider.child(
                    div()
                        .w(look.value_width)
                        .flex_none()
                        .text_right()
                        .text_step(look.value_size)
                        .text_color(look.value_ink)
                        .font_features(tabular_nums())
                        .child(display),
                )
            })
    }
}
