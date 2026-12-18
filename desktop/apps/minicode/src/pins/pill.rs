use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FontWeight, Hsla, IntoElement, ParentElement, Pixels,
    Role, SharedString, Styled, Window, div, prelude::*, px,
};
use minicode_connection::minicode_protocol::sessions::{TaskStatus, TasksBlock};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::glass_pill::{glass_pill, glass_pill_button};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::orb::{Inks, OrbMotion};
use minicode_ui::popover::{Align, Anchor, Popover, PopoverOptions, Side};
use minicode_ui::text::tabular_nums;
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11_5, PX_12_5, TextStep, TypeScaled};
use minicode_ui::{Orb, OrbState, TaskMark, orb_family, orb_palette};

use super::{PinCounts, PopoverTab, STICKY_NOTES, SessionPins};
use crate::settings::appearance::{TasksPlacement, tasks_placement};
use crate::task_card::{TASKS_TITLE, floating_task_rows};

pub const TASKS_AND_STICKY_NOTES: &str = "Tasks and sticky notes";
pub const PINS_PILL: &str = "pins-pill";
pub const PINS_TOGGLE: &str = "pins-toggle";
pub const PINS_LIST: &str = "pins-list";
pub const PINS_SCROLL: &str = "pins-scroll";
pub const PINS_SWITCH: &str = "pins-popover-switch";
pub const PINS_TAB_TASKS: &str = "pins-tab-tasks";
pub const PINS_TAB_NOTES: &str = "pins-tab-notes";
pub const LIST_MAX_WIDTH: f32 = 408.;
pub const LIST_MAX_HEIGHT: f32 = 620.;
const LIST_MIN_WIDTH: f32 = 160.;
const LIST_MIN_HEIGHT: f32 = 120.;
const PANE_MARGIN_X: f32 = 24.;
const VIEWPORT_MARGIN_X: f32 = 16.;
const BOTTOM_CLEARANCE: f32 = 12.;
const FALLBACK_ANCHOR_BOTTOM: f32 = 40.;
const ICON: f32 = 14.;
const PIN_ICON: f32 = 13.5;
const COUNT_GAP: f32 = 4.;
const SUM_GAP: f32 = 7.;
const TOTAL_LEAD_GAP: f32 = 4.;
const SLASH_GAP: f32 = 3.;
const COUNTS_GAP: f32 = 9.;
const BUTTON_X: f32 = 9.;
const SEPARATOR_HEIGHT: f32 = 14.;
const ANCHOR_GAP: f32 = 6.;
const FRAME_BORDER_Y: f32 = 2.;
const SWITCH_WRAP_X: f32 = 12.;
const SWITCH_WRAP_TOP: f32 = 10.;
const SWITCH_WRAP_BOTTOM: f32 = 9.;
const SWITCH_TRACK_PAD: f32 = 2.5;
const SWITCH_TAB_HEIGHT: f32 = 28.;
const SWITCH_TAB_GAP: f32 = 6.;
const SWITCH_TEXT: TextStep = PX_12_5;
const SWITCH_COUNT_TEXT: TextStep = PX_11_5;
const WAITING_DOT: f32 = 6.;
const SWITCH_BAR_HEIGHT: f32 =
    SWITCH_WRAP_TOP + SWITCH_WRAP_BOTTOM + SWITCH_TRACK_PAD * 2. + SWITCH_TAB_HEIGHT + 1.;
const TASKS_PAD_TOP: f32 = 8.;
const TASKS_PAD_BOTTOM: f32 = 10.;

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

pub fn pill_label(tasks: Option<BubbleTasks>, pins: PinCounts, failed: bool) -> String {
    let mut parts = Vec::new();
    if let Some(tasks) = tasks {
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
        parts.push(format!("{} {noun} ({})", tasks.total, detail.join(", ")));
    }
    if failed {
        parts.push("sticky notes unavailable".to_owned());
    } else if pins.open > 0 {
        let noun = if pins.open == 1 { "note" } else { "notes" };
        parts.push(format!("{} open sticky {noun}", pins.open));
    }
    if parts.is_empty() {
        TASKS_AND_STICKY_NOTES.to_owned()
    } else {
        format!("{TASKS_AND_STICKY_NOTES}: {}", parts.join(", "))
    }
}

fn count(key: &'static str, mark: Option<AnyElement>, value: usize, ink: Hsla) -> AnyElement {
    let selector = format!("pins-count-{key}");
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(COUNT_GAP))
        .whitespace_nowrap()
        .text_color(ink)
        .children(mark)
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .font_features(tabular_nums())
                .child(value.to_string()),
        )
        .into_any_element()
}

fn total_label(total: usize, theme: &Theme) -> AnyElement {
    div()
        .debug_selector(|| "pins-count-total".to_owned())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(SLASH_GAP))
        .whitespace_nowrap()
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .child("/"),
        )
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular_nums())
                .text_color(theme.text)
                .child(total.to_string()),
        )
        .into_any_element()
}

fn counts(
    tasks: Option<BubbleTasks>,
    pins: PinCounts,
    failed: bool,
    theme: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    let mut shown = Vec::new();
    let family = orb_family(cx);
    let inks = Inks::for_palette(theme, orb_palette(cx));
    let working_ink: Hsla = inks
        .state_palette(TaskMark::Working.motion(), family)
        .main
        .into();
    let done_ink: Hsla = inks
        .state_palette(TaskMark::Completed.motion(), family)
        .main
        .into();
    let failed_ink: Hsla = inks
        .state_palette(TaskMark::Cancelled.motion(), family)
        .main
        .into();
    if let Some(tasks) = tasks {
        if tasks.in_progress > 0 {
            shown.push(count(
                "in-progress",
                Some(
                    Orb::task("pins-count-orb-in-progress", TaskMark::Working)
                        .size(px(ICON))
                        .family(family)
                        .into_any_element(),
                ),
                tasks.in_progress,
                working_ink,
            ));
        }
        let mut sum_counts = Vec::new();
        if tasks.done == 0 && tasks.cancelled == 0 {
            let pending_mark = (tasks.in_progress == 0).then(|| {
                div()
                    .debug_selector(|| "pins-count-orb-pending".to_owned())
                    .flex_none()
                    .child(
                        Orb::task("pins-count-orb-pending", TaskMark::Pending)
                            .size(px(ICON))
                            .family(family),
                    )
                    .into_any_element()
            });
            sum_counts.push(count("pending", pending_mark, 0, theme.text_tertiary));
        } else {
            if tasks.done > 0 {
                sum_counts.push(count(
                    "done",
                    Some(
                        Orb::task("pins-count-orb-done", TaskMark::Completed)
                            .size(px(ICON))
                            .family(family)
                            .into_any_element(),
                    ),
                    tasks.done,
                    done_ink,
                ));
            }
            if tasks.cancelled > 0 {
                sum_counts.push(count(
                    "cancelled",
                    Some(
                        Orb::task("pins-count-orb-cancelled", TaskMark::Cancelled)
                            .size(px(ICON))
                            .family(family)
                            .into_any_element(),
                    ),
                    tasks.cancelled,
                    failed_ink,
                ));
            }
        }
        shown.push(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(TOTAL_LEAD_GAP))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(SUM_GAP))
                        .children(sum_counts),
                )
                .child(total_label(tasks.total, theme))
                .into_any_element(),
        );
    }
    let has_notes_part = failed || pins.open > 0;
    if tasks.is_some() && has_notes_part {
        shown.push(
            div()
                .debug_selector(|| "pins-count-separator".to_owned())
                .flex_none()
                .w(px(1.))
                .h(px(SEPARATOR_HEIGHT))
                .bg(theme.stroke_strong)
                .into_any_element(),
        );
    }
    if failed {
        shown.push(
            div()
                .debug_selector(|| "pins-count-notes-error".to_owned())
                .flex()
                .flex_none()
                .items_center()
                .text_color(failed_ink)
                .child(
                    Orb::new("pins-count-orb-notes-error")
                        .state(OrbState::Error)
                        .size(px(ICON))
                        .family(family)
                        .flat(),
                )
                .into_any_element(),
        );
    } else if pins.open > 0 {
        let ink = theme.text_secondary;
        let mark = Icon::new(HugeIcon::Pin, px(PIN_ICON), ink).into_any_element();
        shown.push(count("sticky-notes", Some(mark), pins.open, ink));
    }
    shown
}

fn sheet_bounds(
    pane: Option<Bounds<Pixels>>,
    anchor: Option<Bounds<Pixels>>,
    viewport: gpui::Size<Pixels>,
) -> (f32, f32) {
    let viewport_w = f32::from(viewport.width);
    let viewport_h = f32::from(viewport.height);
    let pane_w = pane.map_or(viewport_w, |bounds| f32::from(bounds.size.width));
    let max_w = (pane_w - PANE_MARGIN_X)
        .min(viewport_w - VIEWPORT_MARGIN_X)
        .max(0.);
    let width = LIST_MAX_WIDTH.min(max_w).max(LIST_MIN_WIDTH.min(max_w));

    let anchor_bottom = anchor
        .map(|bounds| f32::from(bounds.bottom()))
        .unwrap_or_else(|| {
            pane.map_or(FALLBACK_ANCHOR_BOTTOM, |bounds| {
                f32::from(bounds.top()) + FALLBACK_ANCHOR_BOTTOM
            })
        });
    let pane_bottom = pane.map_or(viewport_h, |bounds| f32::from(bounds.bottom()));
    let available_h =
        (pane_bottom.min(viewport_h) - anchor_bottom - ANCHOR_GAP - BOTTOM_CLEARANCE).max(0.);
    let max_height = LIST_MAX_HEIGHT
        .min(available_h)
        .max(LIST_MIN_HEIGHT.min(available_h));
    (width, max_height)
}

impl SessionPins {
    fn switch_bar(
        &self,
        active: PopoverTab,
        tasks_progress: String,
        pins: PinCounts,
        failed: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let family = orb_family(cx);
        let error_ink: Hsla = Inks::for_palette(theme, orb_palette(cx))
            .state_palette(OrbMotion::State(OrbState::Error), family)
            .main
            .into();
        let note_count = if failed {
            None
        } else if pins.open > 0 {
            Some(pins.open)
        } else if pins.resolved > 0 {
            Some(pins.resolved)
        } else {
            None
        };
        let tab = |id: &'static str,
                   selected: bool,
                   title: &'static str,
                   count: Option<String>,
                   waiting_dot: bool,
                   target: PopoverTab| {
            let label = match &count {
                Some(count) => format!("{title} {count}"),
                None => title.to_owned(),
            };
            let hover_ink = theme.text_secondary;
            let count_ink = if selected {
                theme.text_secondary
            } else {
                theme.text_tertiary
            };
            div()
                .id(SharedString::from(id))
                .debug_selector(move || id.to_owned())
                .named(Role::Button, label)
                .aria_selected(selected)
                .reachable(minicode_outline(theme))
                .cursor_pointer()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_center()
                .gap(px(SWITCH_TAB_GAP))
                .h(px(SWITCH_TAB_HEIGHT))
                .rounded(RADIUS_DESKTOP.sm)
                .text_step(SWITCH_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .when(selected, |button| {
                    button.bg(theme.fill_selected).text_color(theme.text)
                })
                .when(!selected, |button| {
                    button
                        .text_color(theme.text_tertiary)
                        .hover(move |button| button.text_color(hover_ink))
                })
                .on_click(cx.listener(move |pins, _, _, cx| pins.set_popover_tab(target, cx)))
                .child(title)
                .children(count.map(|count| {
                    div()
                        .text_step(SWITCH_COUNT_TEXT)
                        .font_weight(FontWeight::MEDIUM)
                        .font_features(tabular_nums())
                        .text_color(count_ink)
                        .child(count)
                }))
                .when(waiting_dot, |button| {
                    button.child(
                        div()
                            .flex_none()
                            .size(px(WAITING_DOT))
                            .rounded_full()
                            .bg(error_ink),
                    )
                })
        };
        div()
            .id(PINS_SWITCH)
            .debug_selector(|| PINS_SWITCH.to_owned())
            .flex_none()
            .px(px(SWITCH_WRAP_X))
            .pt(px(SWITCH_WRAP_TOP))
            .pb(px(SWITCH_WRAP_BOTTOM))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .child(
                div()
                    .flex()
                    .p(px(SWITCH_TRACK_PAD))
                    .rounded(RADIUS_DESKTOP.md)
                    .bg(theme.fill_control)
                    .child(tab(
                        PINS_TAB_TASKS,
                        active == PopoverTab::Tasks,
                        TASKS_TITLE,
                        Some(tasks_progress),
                        false,
                        PopoverTab::Tasks,
                    ))
                    .child(tab(
                        PINS_TAB_NOTES,
                        active == PopoverTab::Notes,
                        STICKY_NOTES,
                        note_count.map(|count| count.to_string()),
                        failed,
                        PopoverTab::Notes,
                    )),
            )
            .into_any_element()
    }

    fn pill(
        &mut self,
        pane: Option<Bounds<Pixels>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme(cx);
        let open = self.pill_open;
        let tasks = self.tasks.as_ref().and_then(bubble_tasks);
        let failed = self.feed_error.is_some();
        let pins = if failed {
            PinCounts::default()
        } else {
            self.counts()
        };
        let label = pill_label(tasks, pins, failed);
        let busy = tasks.is_some_and(|counts| counts.in_progress > 0);
        let button = glass_pill_button(PINS_TOGGLE, true, cx)
            .debug_selector(|| PINS_TOGGLE.to_owned())
            .named(Role::Button, label.clone())
            .aria_expanded(open)
            .tooltip(tooltip(label))
            .gap(px(COUNTS_GAP))
            .px(px(BUTTON_X))
            .whitespace_nowrap()
            .when(open, |button| {
                button.bg(theme.fill_selected).text_color(theme.text)
            })
            .on_click(cx.listener(move |pins, _, _, cx| pins.set_pill_open(!open, cx)))
            .children(counts(tasks, pins, failed, &theme, cx));
        let list = open.then(|| {
            let focus = self
                .popover_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            let close = cx.weak_entity();
            let (width, sheet_max_h) =
                sheet_bounds(pane, self.pill_anchor.bounds(), window.viewport_size());
            let has_tasks = self.has_tasks();
            let has_notes = self.has_notes();
            let both = has_tasks && has_notes;
            let active = self.active_tab();
            let switch = both.then(|| {
                let counts = tasks.unwrap_or_default();
                self.switch_bar(
                    active,
                    format!("{}/{}", counts.done, counts.total),
                    pins,
                    failed,
                    &theme,
                    cx,
                )
            });
            let scroll_max_h =
                (sheet_max_h - FRAME_BORDER_Y - if both { SWITCH_BAR_HEIGHT } else { 0. }).max(0.);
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
                .when(active == PopoverTab::Tasks, |scroll| {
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
                })
                .when(active == PopoverTab::Notes, |scroll| {
                    scroll.children(self.floating_notes_section(&theme, cx))
                });
            let body = div()
                .id("pins-dialog")
                .debug_selector(|| PINS_LIST.to_owned())
                .named(Role::Dialog, TASKS_AND_STICKY_NOTES)
                .track_focus(&focus)
                .flex()
                .flex_col()
                .min_h_0()
                .max_h(px((sheet_max_h - FRAME_BORDER_Y).max(0.)))
                .children(switch)
                .child(content);
            Popover::new("pins-popover", Anchor::Slot(self.pill_anchor.clone()))
                .autofocus()
                .options(PopoverOptions {
                    side: Side::Bottom,
                    align: Align::End,
                    gap: px(ANCHOR_GAP),
                    width: Some(px(width)),
                    max_height: Some(px(sheet_max_h)),
                    ..PopoverOptions::default()
                })
                .on_dismiss(move |_, _, cx| {
                    let _ = close.update(cx, |pins, cx| pins.set_pill_open(false, cx));
                })
                .child(body)
        });
        glass_pill(PINS_PILL, busy, button, cx)
            .debug_selector(|| PINS_PILL.to_owned())
            .child(self.pill_anchor.probe())
            .children(list)
            .into_any_element()
    }
}

pub fn pins_pill(
    pins: &Entity<SessionPins>,
    pane: Option<Bounds<Pixels>>,
    window: &Window,
    cx: &mut App,
) -> Option<AnyElement> {
    if tasks_placement(cx) != TasksPlacement::Floating || !pins.read(cx).has_content() {
        return None;
    }
    Some(pins.update(cx, |pins, cx| pins.pill(pane, window, cx)))
}
