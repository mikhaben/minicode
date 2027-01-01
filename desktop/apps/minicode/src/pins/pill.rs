use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FontWeight, IntoElement, ParentElement, Pixels, Role,
    Styled, Window, div, prelude::*, px,
};
use minicode_connection::minicode_protocol::sessions::{TaskStatus, TasksBlock};
use minicode_ui::a11y::Named;
use minicode_ui::glass_pill::{glass_pill, glass_pill_button};
use minicode_ui::icon::Icon;
use minicode_ui::popover::{Align, Anchor, Popover, PopoverOptions, Side};
use minicode_ui::text::tabular_nums;
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::TypeScaled;

use super::SessionPins;
use crate::composer::{BUBBLE_HEIGHT, BUBBLE_PAD, BUBBLE_TEXT, bubble_glass};
use crate::project_picker::SEGMENT_MARK;
use crate::settings::appearance::{TasksPlacement, tasks_placement};
use crate::task_card::{TASKS_ICON, TASKS_TITLE, floating_task_rows};

pub const PINS_PILL: &str = "pins-pill";
pub const PINS_TOGGLE: &str = "pins-toggle";
pub const PINS_ICON: &str = "pins-icon";
pub const PINS_LIST: &str = "pins-list";
pub const PINS_SCROLL: &str = "pins-scroll";
pub const LIST_MAX_WIDTH: f32 = 408.;
pub const LIST_MAX_HEIGHT: f32 = 620.;
const LIST_MIN_WIDTH: f32 = 160.;
const LIST_MIN_HEIGHT: f32 = 120.;
const PANE_MARGIN_X: f32 = 24.;
const VIEWPORT_MARGIN_X: f32 = 16.;
const CLEARANCE_Y: f32 = 12.;
const FALLBACK_ANCHOR_BOTTOM: f32 = 40.;
const BUTTON_X: f32 = 9.;
const ANCHOR_GAP: f32 = 6.;
const FRAME_BORDER_Y: f32 = 2.;
const TASKS_PAD_TOP: f32 = 8.;
const TASKS_PAD_BOTTOM: f32 = 10.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillPlace {
    TopControls,
    AboveComposer,
}

impl PillPlace {
    fn list_side(self) -> Side {
        match self {
            PillPlace::TopControls => Side::Bottom,
            PillPlace::AboveComposer => Side::Top,
        }
    }
}

struct Sheet {
    width: f32,
    max_height: f32,
    align: Align,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BubbleTasks {
    pub in_progress: usize,
    pub done: usize,
    pub cancelled: usize,
    pub pending: usize,
    pub total: usize,
}

pub fn bubble_tasks(tasks: &TasksBlock) -> Option<BubbleTasks> {
    let mut out = BubbleTasks::default();
    for item in &tasks.items {
        match item.status {
            TaskStatus::InProgress => out.in_progress += 1,
            TaskStatus::Completed => out.done += 1,
            TaskStatus::Cancelled => out.cancelled += 1,
            TaskStatus::Pending => out.pending += 1,
            TaskStatus::Unknown => continue,
        }
        out.total += 1;
    }
    (out.total > 0).then_some(out)
}

pub fn pill_label(tasks: BubbleTasks) -> String {
    let mut detail = Vec::new();
    if tasks.in_progress > 0 {
        detail.push(format!("{} working", tasks.in_progress));
    }
    if tasks.done > 0 {
        detail.push(format!("{} done", tasks.done));
    }
    if tasks.cancelled > 0 {
        detail.push(format!("{} cancelled", tasks.cancelled));
    }
    if tasks.pending > 0 {
        detail.push(format!("{} pending", tasks.pending));
    }
    let noun = if tasks.total == 1 { "task" } else { "tasks" };
    format!(
        "{TASKS_TITLE}: {} {noun} ({})",
        tasks.total,
        detail.join(", ")
    )
}

fn progress(tasks: BubbleTasks) -> AnyElement {
    let text = format!("{}/{}", tasks.done + tasks.cancelled, tasks.total);
    let selector = format!("pins-progress {text}");
    div()
        .debug_selector(move || selector)
        .font_weight(FontWeight::MEDIUM)
        .font_features(tabular_nums())
        .child(text)
        .into_any_element()
}

fn sheet(
    place: PillPlace,
    pane: Option<Bounds<Pixels>>,
    anchor: Option<Bounds<Pixels>>,
    viewport: gpui::Size<Pixels>,
) -> Sheet {
    let viewport_w = f32::from(viewport.width);
    let viewport_h = f32::from(viewport.height);
    let pane_w = pane.map_or(viewport_w, |bounds| f32::from(bounds.size.width));
    let max_w = (pane_w - PANE_MARGIN_X)
        .min(viewport_w - VIEWPORT_MARGIN_X)
        .max(0.);
    let width = LIST_MAX_WIDTH.min(max_w).max(LIST_MIN_WIDTH.min(max_w));
    let pane_left = pane.map_or(0., |bounds| f32::from(bounds.left()));
    let (room_left, room_right) = anchor.map_or((max_w, 0.), |anchor| {
        let margin = PANE_MARGIN_X / 2.;
        (
            f32::from(anchor.right()) - pane_left - margin,
            pane_left + pane_w - margin - f32::from(anchor.left()),
        )
    });
    let (align, room_w) = if room_left >= width.min(room_right) {
        (Align::End, room_left)
    } else {
        (Align::Start, room_right)
    };
    let width = width.min(room_w.max(0.));

    let pane_top = pane.map_or(0., |bounds| f32::from(bounds.top()));
    let pane_bottom = pane
        .map_or(viewport_h, |bounds| f32::from(bounds.bottom()))
        .min(viewport_h);
    let room_h = match place {
        PillPlace::TopControls => {
            pane_bottom
                - anchor.map_or(pane_top + FALLBACK_ANCHOR_BOTTOM, |bounds| {
                    f32::from(bounds.bottom())
                })
        }
        PillPlace::AboveComposer => {
            anchor.map_or(pane_bottom, |bounds| f32::from(bounds.top())) - pane_top
        }
    };
    let available_h = (room_h - ANCHOR_GAP - CLEARANCE_Y).max(0.);
    let max_height = LIST_MAX_HEIGHT
        .min(available_h)
        .max(LIST_MIN_HEIGHT.min(available_h));
    Sheet {
        width,
        max_height,
        align,
    }
}

impl SessionPins {
    fn pill(
        &mut self,
        place: PillPlace,
        pane: Option<Bounds<Pixels>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme(cx);
        let open = self.pill_open;
        let Some(tasks) = self.tasks.as_ref().and_then(bubble_tasks) else {
            return div().into_any_element();
        };
        let label = pill_label(tasks);
        let button = glass_pill_button(PINS_TOGGLE, true, cx)
            .debug_selector(|| PINS_TOGGLE.to_owned())
            .named(Role::Button, label.clone())
            .aria_expanded(open)
            .tooltip(tooltip(label))
            .px(px(BUTTON_X))
            .whitespace_nowrap()
            .when(open, |button| {
                button.bg(theme.fill_selected).text_color(theme.text)
            })
            .on_click(cx.listener(move |pins, _, _, cx| pins.set_pill_open(!open, cx)))
            .child(
                div()
                    .debug_selector(|| PINS_ICON.to_owned())
                    .flex_none()
                    .child(Icon::new(
                        TASKS_ICON,
                        px(SEGMENT_MARK),
                        if open {
                            theme.text
                        } else {
                            theme.text_tertiary
                        },
                    )),
            )
            .child(progress(tasks));
        let list = open.then(|| {
            let focus = self
                .popover_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            let close = cx.weak_entity();
            let sheet = sheet(
                place,
                pane,
                self.pill_anchor.bounds(),
                window.viewport_size(),
            );
            let scroll_max_h = (sheet.max_height - FRAME_BORDER_Y).max(0.);
            let toggle_fold = {
                let entity = cx.weak_entity();
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    let _ = entity.update(cx, |pins, cx| pins.toggle_fold_done(cx));
                })
            };
            let content = div()
                .id(PINS_LIST)
                .debug_selector(|| PINS_SCROLL.to_owned())
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .max_h(px(scroll_max_h))
                .overflow_y_scroll()
                .track_scroll(&self.tasks_scroll)
                .map(|scroll| {
                    let rows = self
                        .tasks
                        .as_ref()
                        .map(|block| {
                            floating_task_rows(
                                block,
                                self.is_fold_done(block),
                                toggle_fold,
                                &theme,
                                cx,
                            )
                        })
                        .unwrap_or_default();
                    scroll
                        .pt(px(TASKS_PAD_TOP))
                        .pb(px(TASKS_PAD_BOTTOM))
                        .children(rows)
                });
            let body = div()
                .id("pins-dialog")
                .debug_selector(|| PINS_LIST.to_owned())
                .named(Role::Dialog, TASKS_TITLE)
                .track_focus(&focus)
                .flex()
                .flex_col()
                .min_h_0()
                .max_h(px(scroll_max_h))
                .child(content);
            Popover::new("pins-popover", Anchor::Slot(self.pill_anchor.clone()))
                .autofocus()
                .options(PopoverOptions {
                    side: place.list_side(),
                    align: sheet.align,
                    gap: px(ANCHOR_GAP),
                    width: Some(px(sheet.width)),
                    max_height: Some(px(sheet.max_height)),
                    ..PopoverOptions::default()
                })
                .on_dismiss(move |_, _, cx| {
                    let _ = close.update(cx, |pins, cx| pins.set_pill_open(false, cx));
                })
                .child(body)
        });
        let shell = match place {
            PillPlace::TopControls => glass_pill(PINS_PILL, false, button, cx),
            PillPlace::AboveComposer => div()
                .id(PINS_PILL)
                .flex()
                .flex_none()
                .items_center()
                .h(px(BUBBLE_HEIGHT))
                .px(px(BUBBLE_PAD))
                .map(|shell| bubble_glass(shell, &theme, cx))
                .text_step(BUBBLE_TEXT)
                .text_color(theme.text_secondary)
                .child(button),
        };
        shell
            .debug_selector(|| PINS_PILL.to_owned())
            .child(self.pill_anchor.probe())
            .children(list)
            .into_any_element()
    }
}

pub fn pins_pill(
    pins: &Entity<SessionPins>,
    place: PillPlace,
    pane: Option<Bounds<Pixels>>,
    window: &Window,
    cx: &mut App,
) -> Option<AnyElement> {
    if tasks_placement(cx) != TasksPlacement::Floating || !pins.read(cx).has_tasks() {
        return None;
    }
    Some(pins.update(cx, |pins, cx| pins.pill(place, pane, window, cx)))
}
