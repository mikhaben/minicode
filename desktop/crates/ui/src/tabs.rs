use crate::type_scale::{PX_13, PX_14, TextStep, TypeScaled};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, ElementId, Entity, FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Outline, ParentElement, Pixels, Point, RenderOnce, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, RADIUS_DESKTOP, Theme};

use crate::a11y::Named;
use crate::focus::Reachable;
use crate::icon::{HugeIcon, Icon};
use crate::transition;

pub const DRAG_START: Pixels = px(4.);
pub const DRAG_OUT_PULL: Pixels = px(24.);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabLook {
    pub strip_gap: Pixels,
    pub strip_padding_left: Pixels,
    pub strip_padding_right: Pixels,
    pub slot_width: Pixels,
    pub slot_min_width: Pixels,
    pub height: Pixels,
    pub radius: Pixels,
    pub padding_left: Pixels,
    pub padding_right: Pixels,
    pub padding_right_closable: Pixels,
    pub gap: Pixels,
    pub text_size: TextStep,
    pub weight: FontWeight,
    pub ink: Hsla,
    pub hover_fill: Hsla,
    pub hover_ink: Hsla,
    pub active_fill: Hsla,
    pub active_ink: Hsla,
    pub close_size: Pixels,
    pub close_icon: Pixels,
    pub close_radius: Pixels,
    pub close_inset: Pixels,
    pub close_ink: Hsla,
    pub close_hover_fill: Hsla,
    pub close_hover_ink: Hsla,
    pub close_on_active: bool,
    pub dirty_size: Pixels,
    pub dirty: Hsla,
    pub ring: Outline,
    pub chevron_size: Pixels,
    pub chevron_inset: Pixels,
    pub chevron_fill: Hsla,
    pub chevron_hover_fill: Hsla,
    pub chevron_ink: Hsla,
    pub chevron_hover_ink: Hsla,
}

impl TabLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            strip_gap: px(2.),
            strip_padding_left: px(4.),
            strip_padding_right: px(10.),
            slot_width: px(224.),
            slot_min_width: px(112.),
            height: px(30.),
            radius: RADIUS_DESKTOP.sm,
            padding_left: px(8.),
            padding_right: px(10.),
            padding_right_closable: px(28.),
            gap: px(6.),
            text_size: PX_13,
            weight: FontWeight::NORMAL,
            ink: theme.text_tertiary,
            hover_fill: theme.fill_subtle,
            hover_ink: theme.text,
            active_fill: theme.fill_selected,
            active_ink: theme.text,
            close_size: px(20.),
            close_icon: px(12.),
            close_radius: RADIUS_DESKTOP.xs,
            close_inset: px(4.),
            close_ink: theme.text_tertiary,
            close_hover_fill: theme.fill_control,
            close_hover_ink: theme.text,
            close_on_active: false,
            dirty_size: px(6.),
            dirty: theme.text_secondary,
            ring: crate::focus::minicode_outline(theme),
            chevron_size: px(26.),
            chevron_inset: px(4.),
            chevron_fill: theme.fill_control,
            chevron_hover_fill: theme.fill_strong,
            chevron_ink: theme.text_secondary,
            chevron_hover_ink: theme.text,
        }
    }

    pub fn minicode_surface(theme: &Theme) -> Self {
        Self {
            close_on_active: true,
            ..Self::minicode(theme)
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            strip_gap: px(4.),
            strip_padding_left: px(8.),
            strip_padding_right: px(8.),
            slot_width: px(224.),
            slot_min_width: px(112.),
            height: px(36.),
            radius: tokens.r_sm,
            padding_left: px(12.),
            padding_right: px(12.),
            padding_right_closable: px(32.),
            gap: px(8.),
            text_size: PX_14,
            weight: FontWeight(560.),
            ink: tokens.ink2,
            hover_fill: tokens.sunk,
            hover_ink: tokens.ink,
            active_fill: tokens.sunk2,
            active_ink: tokens.ink,
            close_size: px(22.),
            close_icon: px(14.),
            close_radius: tokens.r_xs,
            close_inset: px(6.),
            close_ink: tokens.ink3,
            close_hover_fill: tokens.sunk2,
            close_hover_ink: tokens.ink,
            close_on_active: false,
            dirty_size: px(7.),
            dirty: tokens.accent,
            ring: crate::focus::minibot_outline(tokens),
            chevron_size: px(28.),
            chevron_inset: px(4.),
            chevron_fill: tokens.sunk,
            chevron_hover_fill: tokens.sunk2,
            chevron_ink: tokens.ink2,
            chevron_hover_ink: tokens.ink,
        }
    }
}

type FocusedTrailing = Box<dyn FnOnce(&crate::focus::ButtonFocus) -> AnyElement>;

pub struct TabSpec {
    pub key: SharedString,
    pub label: SharedString,
    pub tooltip: Option<SharedString>,
    pub accessible_name: Option<SharedString>,
    pub icon: Option<AnyElement>,
    pub trailing: Option<AnyElement>,
    focused_trailing: Option<FocusedTrailing>,
    pub preview: bool,
    pub dirty: bool,
    pub closable: bool,
}

impl TabSpec {
    pub fn new(key: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            tooltip: None,
            accessible_name: None,
            icon: None,
            trailing: None,
            focused_trailing: None,
            preview: false,
            dirty: false,
            closable: true,
        }
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    pub fn accessible_name(mut self, name: impl Into<SharedString>) -> Self {
        self.accessible_name = Some(name.into());
        self
    }

    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }

    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    pub fn trailing_with_focus(
        mut self,
        trailing: impl FnOnce(&crate::focus::ButtonFocus) -> AnyElement + 'static,
    ) -> Self {
        self.focused_trailing = Some(Box::new(trailing));
        self
    }

    pub fn preview(mut self, preview: bool) -> Self {
        self.preview = preview;
        self
    }

    pub fn dirty(mut self, dirty: bool) -> Self {
        self.dirty = dirty;
        self
    }

    pub fn closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }
}

pub fn drop_slot(lefts: &[Pixels], from: usize, offset: Pixels) -> usize {
    let start = lefts[from];
    lefts
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            (**a - start - offset)
                .abs()
                .partial_cmp(&(**b - start - offset).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map_or(from, |(index, _)| index)
}

pub fn shift_for(index: usize, from: usize, to: usize, offset: Pixels, lefts: &[Pixels]) -> Pixels {
    if index == from {
        return offset;
    }
    if from < to && index > from && index <= to {
        return lefts[index - 1] - lefts[index];
    }
    if from > to && index >= to && index < from {
        return lefts[index + 1] - lefts[index];
    }
    px(0.)
}

pub fn moved<T: Clone>(items: &[T], from: usize, to: usize) -> Vec<T> {
    let mut items = items.to_vec();
    let item = items.remove(from);
    items.insert(to.min(items.len()), item);
    items
}

#[derive(Clone, Debug)]
struct Drag {
    from: usize,
    to: usize,
    origin: Point<Pixels>,
    offset: Pixels,
    active: bool,
    out: bool,
    lefts: Vec<Pixels>,
}

#[derive(Clone, Default)]
struct StripState {
    scroll: ScrollHandle,
    strip: Rc<Cell<Option<Bounds<Pixels>>>>,
    drag: Rc<RefCell<Option<Drag>>>,
    skip_click: Rc<Cell<bool>>,
    shown: Rc<RefCell<Option<SharedString>>>,
    epoch: Rc<Cell<u64>>,
}

type KeyHandler = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;
type PointHandler = Rc<dyn Fn(&SharedString, Point<Pixels>, &mut Window, &mut App)>;
type EmptyHandler = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;
type ReorderHandler = Rc<dyn Fn(Vec<SharedString>, &SharedString, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct TabStrip {
    id: ElementId,
    label: SharedString,
    tabs: Vec<TabSpec>,
    active: Option<SharedString>,
    look: TabLook,
    on_select: Option<KeyHandler>,
    on_close: Option<KeyHandler>,
    on_pin: Option<KeyHandler>,
    on_reorder: Option<ReorderHandler>,
    on_drag_out: Option<PointHandler>,
    on_context_menu: Option<PointHandler>,
    slot_role: Role,
    overflow_buttons: bool,
    on_empty_mouse_down: Option<EmptyHandler>,
}

impl TabStrip {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        tabs: Vec<TabSpec>,
        active: Option<SharedString>,
        look: TabLook,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            tabs,
            active,
            look,
            on_select: None,
            on_close: None,
            on_pin: None,
            on_reorder: None,
            on_drag_out: None,
            on_context_menu: None,
            slot_role: Role::Tab,
            overflow_buttons: false,
            on_empty_mouse_down: None,
        }
    }

    pub fn overflow_buttons(mut self) -> Self {
        self.overflow_buttons = true;
        self
    }

    pub fn on_empty_mouse_down(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_empty_mouse_down = Some(Rc::new(handler));
        self
    }

    pub fn slot_role(mut self, role: Role) -> Self {
        self.slot_role = role;
        self
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }

    pub fn on_close(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }

    pub fn on_pin(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_pin = Some(Rc::new(handler));
        self
    }

    pub fn on_reorder(
        mut self,
        handler: impl Fn(Vec<SharedString>, &SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_reorder = Some(Rc::new(handler));
        self
    }

    pub fn on_drag_out(
        mut self,
        handler: impl Fn(&SharedString, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_drag_out = Some(Rc::new(handler));
        self
    }

    pub fn on_context_menu(
        mut self,
        handler: impl Fn(&SharedString, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_context_menu = Some(Rc::new(handler));
        self
    }
}

pub const SCROLL_TABS_LEFT: &str = "Scroll tabs left";
pub const SCROLL_TABS_RIGHT: &str = "Scroll tabs right";
const SCROLL_STEP_MIN: Pixels = px(112.);
const SCROLL_STEP_SHARE: f32 = 0.6;

pub fn overflow_edges(scrolled: Pixels, max: Pixels) -> (bool, bool) {
    if max <= px(1.) {
        return (false, false);
    }
    (scrolled > px(1.), scrolled < max - px(1.))
}

fn scroll_by(scroll: &ScrollHandle, direction: f32) {
    let width = scroll.bounds().size.width;
    let step = (width * SCROLL_STEP_SHARE).max(SCROLL_STEP_MIN);
    let offset = scroll.offset();
    let max = scroll.max_offset().x;
    let next = (offset.x - step * direction).clamp(-max, px(0.));
    scroll.set_offset(gpui::point(next, offset.y));
}

fn chevron(
    id: &ElementId,
    look: TabLook,
    left: bool,
    scroll: ScrollHandle,
    cx: &mut App,
) -> impl IntoElement {
    let (label, icon, side) = if left {
        (SCROLL_TABS_LEFT, HugeIcon::ChevronLeft, "left")
    } else {
        (SCROLL_TABS_RIGHT, HugeIcon::ChevronRight, "right")
    };
    let selector = format!("{id}-scroll-{side}");
    let (hover_fill, hover_ink) = (look.chevron_hover_fill, look.chevron_hover_ink);
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .children(crate::locator::locator(
            cx,
            crate::locator::Target::Press,
            Some(format!("{id}-scroll-{side}").into()),
            label.into(),
        ))
        .named(Role::Button, label)
        .reachable(look.ring)
        .absolute()
        .top_0()
        .bottom_0()
        .my_auto()
        .when(left, |button| button.left(look.chevron_inset))
        .when(!left, |button| button.right(look.chevron_inset))
        .size(look.chevron_size)
        .flex()
        .items_center()
        .justify_center()
        .rounded(look.radius)
        .bg(look.chevron_fill)
        .text_color(look.chevron_ink)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_fill).text_color(hover_ink))
        .child(Icon::new(icon, px(14.), look.chevron_ink))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            scroll_by(&scroll, if left { -1. } else { 1. });
            window.refresh();
        })
}

fn start_drag(state: &StripState, from: usize, count: usize, origin: Point<Pixels>) {
    state.skip_click.set(false);
    if count < 2 {
        return;
    }
    let lefts: Option<Vec<Pixels>> = (0..count)
        .map(|index| state.scroll.bounds_for_item(index).map(|b| b.left()))
        .collect();
    let Some(lefts) = lefts else {
        return;
    };
    *state.drag.borrow_mut() = Some(Drag {
        from,
        to: from,
        origin,
        offset: px(0.),
        active: false,
        out: false,
        lefts,
    });
}

fn move_drag(state: &StripState, event: &MouseMoveEvent, window: &mut Window) {
    let mut slot = state.drag.borrow_mut();
    let Some(drag) = slot.as_mut() else {
        return;
    };
    if event.pressed_button != Some(MouseButton::Left) {
        *slot = None;
        window.refresh();
        return;
    }
    let delta = event.position.x - drag.origin.x;
    let bottom = state.strip.get().map_or(drag.origin.y, |b| b.bottom());
    let pulled = event.position.y - bottom;
    if !drag.active && delta.abs() < DRAG_START && pulled < DRAG_START {
        return;
    }
    drag.active = true;
    if pulled <= px(0.) {
        drag.out = false;
    } else if pulled >= DRAG_OUT_PULL {
        drag.out = true;
    }
    if drag.out {
        drag.offset = px(0.);
        drag.to = drag.from;
    } else {
        let start = drag.lefts[drag.from];
        let first = drag.lefts[0];
        let last = drag.lefts[drag.lefts.len() - 1];
        drag.offset = delta.clamp(first - start, last - start);
        drag.to = drop_slot(&drag.lefts, drag.from, drag.offset);
    }
    window.refresh();
}

fn slot_name(strip: &ElementId, index: usize) -> SharedString {
    SharedString::from(format!("{strip}-tab-{index}"))
}

impl RenderOnce for TabStrip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window
            .use_keyed_state(self.id.clone(), cx, |_, _| StripState::default())
            .read(cx)
            .clone();
        let look = self.look;
        let id = self.id;
        let keys: Rc<Vec<SharedString>> =
            Rc::new(self.tabs.iter().map(|t| t.key.clone()).collect());
        let count = keys.len();
        let drag = state.drag.borrow().clone().filter(|d| d.active);
        if drag.is_none() && *state.shown.borrow() != self.active {
            if let Some(index) = self
                .active
                .as_ref()
                .and_then(|active| keys.iter().position(|key| key == active))
            {
                state.scroll.scroll_to_item(index);
            }
            *state.shown.borrow_mut() = self.active.clone();
        }
        let watcher = {
            let state = state.clone();
            let keys = keys.clone();
            let reorder = self.on_reorder.clone();
            let drag_out = self.on_drag_out.clone();
            canvas(
                {
                    let strip = state.strip.clone();
                    move |bounds, _, _| strip.set(Some(bounds))
                },
                move |_, _, window, _| {
                    let Some(active) = state.drag.borrow().as_ref().map(|drag| drag.active) else {
                        return;
                    };
                    if active {
                        window.set_window_cursor_style(CursorStyle::ClosedHand);
                    }
                    let moving = state.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                        if phase == DispatchPhase::Bubble {
                            move_drag(&moving, event, window);
                        }
                    });
                    let released = state.clone();
                    let keys = keys.clone();
                    let reorder = reorder.clone();
                    let drag_out = drag_out.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                            return;
                        }
                        let Some(drag) = released.drag.borrow_mut().take() else {
                            return;
                        };
                        window.refresh();
                        if !drag.active {
                            return;
                        }
                        released.epoch.set(released.epoch.get() + 1);
                        released.skip_click.set(true);
                        let key = keys[drag.from].clone();
                        if drag.out {
                            if let Some(drag_out) = drag_out.as_ref() {
                                drag_out(&key, event.position, window, cx);
                            }
                        } else if drag.to != drag.from
                            && let Some(reorder) = reorder.as_ref()
                        {
                            reorder(moved(&keys, drag.from, drag.to), &key, window, cx);
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
        };
        let draggable = self.on_reorder.is_some() || self.on_drag_out.is_some();
        let reordering = drag.is_some();
        let faces: Vec<(Hsla, Hsla, Entity<bool>)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let hovered = window.use_keyed_state(
                    SharedString::from(format!("{}-hovered", slot_name(&id, index))),
                    cx,
                    |_, _| false,
                );
                let lifted = match &drag {
                    Some(drag) => drag.from == index,
                    None => *hovered.read(cx),
                };
                let (fill, ink) = if self.active.as_ref() == Some(&tab.key) {
                    (look.active_fill, look.active_ink)
                } else if lifted {
                    (look.hover_fill, look.hover_ink)
                } else {
                    (gpui::transparent_black(), look.ink)
                };
                let fill = transition::color(
                    SharedString::from(format!("{id}-tab-{}-fill", tab.key)),
                    fill,
                    transition::FEEDBACK,
                    window,
                    cx,
                );
                let ink = transition::color(
                    SharedString::from(format!("{id}-tab-{}-ink", tab.key)),
                    ink,
                    transition::FEEDBACK,
                    window,
                    cx,
                );
                (fill, ink, hovered)
            })
            .collect();
        let tabs = self.tabs.into_iter().zip(faces).enumerate().map(
            |(index, (tab, (fill, ink, hovered)))| {
                let active = self.active.as_ref() == Some(&tab.key);
                let group = slot_name(&id, index);
                let focused_trailing = tab.focused_trailing.map(|trailing| {
                    let focus = crate::focus::tab_stop(
                        SharedString::from(format!("{id}-tab-{}-focus", tab.key)),
                        window,
                        cx,
                    );
                    let element = trailing(&focus);
                    (focus, element)
                });
                let (focus, trailing) = match focused_trailing {
                    Some((focus, trailing)) => (Some(focus), Some(trailing)),
                    None => (None, tab.trailing),
                };
                let shift = drag.as_ref().map_or(px(0.), |d| {
                    shift_for(index, d.from, d.to, d.offset, &d.lefts)
                });
                let shift = if drag.as_ref().is_some_and(|d| d.from == index) {
                    shift
                } else {
                    px(transition::value(
                        SharedString::from(format!(
                            "{id}-tab-{}-shift-{}",
                            tab.key,
                            state.epoch.get()
                        )),
                        f32::from(shift),
                        transition::SORT,
                        window,
                        cx,
                    ))
                };
                let key = tab.key.clone();
                let tooltip = tab.tooltip.clone().unwrap_or_else(|| tab.label.clone());
                let close = tab.closable.then(|| {
                    let visible = (active && look.close_on_active) || *hovered.read(cx);
                    let opacity = transition::color(
                        SharedString::from(format!("{id}-tab-{}-close-opacity", tab.key)),
                        Hsla {
                            a: if visible { 1. } else { 0. },
                            ..Hsla::default()
                        },
                        transition::FEEDBACK,
                        window,
                        cx,
                    )
                    .a;
                    let close = self.on_close.clone();
                    let key = key.clone();
                    let (hover_fill, hover_ink) = (look.close_hover_fill, look.close_hover_ink);
                    div()
                        .id(SharedString::from(format!("{group}-close")))
                        .children(crate::locator::locator(
                            cx,
                            if close.is_some() {
                                crate::locator::Target::Press
                            } else {
                                crate::locator::Target::Surface
                            },
                            Some(format!("{group}-close").into()),
                            format!("Close {}", tab.label).into(),
                        ))
                        .debug_selector(|| format!("{group}-close"))
                        .named(
                            Role::Button,
                            SharedString::from(format!("Close {}", tab.label)),
                        )
                        .tooltip(crate::tooltip::tooltip(format!("Close {}", tab.label)))
                        .absolute()
                        .right(look.close_inset)
                        .top((look.height - look.close_size) / 2.)
                        .size(look.close_size)
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(look.close_radius)
                        .text_color(look.close_ink)
                        .opacity(opacity)
                        .reachable(look.ring)
                        .focus_visible(|style| style.opacity(1.))
                        .when(reordering, |button| button.invisible())
                        .hover(move |style| style.bg(hover_fill).text_color(hover_ink))
                        .child(Icon::new(HugeIcon::X, look.close_icon, look.close_ink))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when_some(close, move |button, close| {
                            button.on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                close(&key, window, cx);
                            })
                        })
                });
                let face = div()
                    .relative()
                    .flex()
                    .h(look.height)
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap(look.gap)
                    .rounded(look.radius)
                    .pl(look.padding_left)
                    .pr(if tab.closable {
                        look.padding_right_closable
                    } else {
                        look.padding_right
                    })
                    .text_step(look.text_size)
                    .font_weight(look.weight)
                    .text_color(ink)
                    .bg(fill)
                    .children(tab.icon)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .when(tab.preview, |label| label.italic())
                                    .child(tab.label.clone()),
                            )
                            .when(tab.dirty, |label| {
                                label.child(
                                    div()
                                        .flex_none()
                                        .size(look.dirty_size)
                                        .rounded_full()
                                        .bg(look.dirty),
                                )
                            })
                            .children(trailing),
                    )
                    .children(close);
                let select = self.on_select.clone();
                let pin = self.on_pin.clone();
                let middle = self.on_close.clone().filter(|_| tab.closable);
                let menu = self.on_context_menu.clone();
                let press = state.clone();
                let skip = state.skip_click.clone();
                let (select_key, pin_key, middle_key, menu_key) =
                    (key.clone(), key.clone(), key.clone(), key.clone());
                div()
                    .id(ElementId::NamedInteger(group.clone(), 0))
                    .debug_selector(|| group.to_string())
                    .group(group.clone())
                    .children(crate::locator::locator(
                        cx,
                        crate::locator::Target::Press,
                        Some(group.clone()),
                        tooltip.clone(),
                    ))
                    .tooltip(crate::tooltip::tooltip(tooltip.clone()))
                    .named(
                        self.slot_role,
                        tab.accessible_name
                            .clone()
                            .unwrap_or_else(|| tab.label.clone()),
                    )
                    .when(self.slot_role == Role::Tab, |slot| {
                        slot.aria_selected(active)
                    })
                    .when_some(focus.as_ref(), |slot, focus| {
                        use crate::focus::TracksButton;
                        slot.track_button(focus).focus_visible(|style| {
                            style.outline(look.ring.width, look.ring.offset, look.ring.color)
                        })
                    })
                    .when(focus.is_none(), |slot| slot.reachable(look.ring))
                    .relative()
                    .flex()
                    .h_full()
                    .w(look.slot_width)
                    .min_w(look.slot_min_width)
                    .flex_shrink(1.)
                    .items_center()
                    .left(shift)
                    .on_hover(move |entered, window, cx| {
                        hovered.update(cx, |hovered, _| *hovered = *entered);
                        window.refresh();
                    })
                    .child(face)
                    .when(draggable, |slot| {
                        slot.on_mouse_down(
                            MouseButton::Left,
                            move |event: &MouseDownEvent, window, _| {
                                start_drag(&press, index, count, event.position);
                                window.refresh();
                            },
                        )
                    })
                    .when_some(middle, move |slot, close| {
                        slot.on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                            cx.stop_propagation();
                            close(&middle_key, window, cx);
                        })
                    })
                    .when_some(menu, move |slot, menu| {
                        slot.on_mouse_down(
                            MouseButton::Right,
                            move |event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                menu(&menu_key, event.position, window, cx);
                            },
                        )
                    })
                    .on_click(move |event, window, cx| {
                        if skip.replace(false) {
                            return;
                        }
                        if event.click_count() == 2
                            && let Some(pin) = pin.as_ref()
                        {
                            pin(&pin_key, window, cx);
                            return;
                        }
                        if let Some(select) = select.as_ref() {
                            select(&select_key, window, cx);
                        }
                    })
            },
        );
        let strip = div()
            .id(id.clone())
            .named(Role::TabList, self.label)
            .relative()
            .flex()
            .h_full()
            .min_w_0()
            .items_center()
            .gap(look.strip_gap)
            .pl(look.strip_padding_left)
            .pr(look.strip_padding_right)
            .overflow_x_scroll()
            .track_scroll(&state.scroll)
            .children(tabs)
            .children(self.on_empty_mouse_down.map(|handler| {
                div()
                    .id(SharedString::from(format!("{id}-empty")))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("{id}-empty")
                    })
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        handler(event, window, cx)
                    })
            }));
        let (left, right) = overflow_edges(-state.scroll.offset().x, state.scroll.max_offset().x);
        div()
            .relative()
            .flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .child(strip.flex_1())
            .child(watcher)
            .when(self.overflow_buttons && left, |area| {
                area.child(chevron(&id, look, true, state.scroll.clone(), cx))
            })
            .when(self.overflow_buttons && right, |area| {
                area.child(chevron(&id, look, false, state.scroll.clone(), cx))
            })
            .into_any_element()
    }
}
