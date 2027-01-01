use std::rc::Rc;

use crate::session_review::{docked_card, docked_shell};
use gpui::Role;
use gpui::{
    AnyElement, App, Div, FontWeight, IntoElement, RenderOnce, ScrollHandle, SharedString, Window,
    div, prelude::*, px,
};
use minicode_app_client::rules::task_list::{
    current_task_index, shown_task_items, task_list_progress_label,
};
use minicode_connection::minicode_protocol::sessions::{TaskItem, TaskStatus, TasksBlock};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::markdown::{FindMarks, find_marked};
use minicode_ui::orb::Inks;
use minicode_ui::type_scale::{PX_10, PX_11_5, PX_12, PX_12_5, PX_13, TextStep, TypeScaled};
use minicode_ui::{Orb, TaskMark, orb_family, orb_palette};

pub const TASKS_TITLE: &str = "Tasks";
pub const TASK_PROGRESS: &str = "Task progress";
const OUTER_PAD_X: f32 = 16.;
const OUTER_PAD_Y: f32 = 4.;
const CARD_BOTTOM: f32 = 8.;
const HEADER_GAP: f32 = 8.;
const HEADER_PAD_X: f32 = 12.;
const HEADER_PAD_Y: f32 = 8.;
const HEADER_ICON: f32 = 16.;
const HEADER_ICON_TOP: f32 = 2.;
const TITLE_GAP: f32 = 12.;
const TITLE_TEXT: TextStep = PX_12;
const PILL_PAD_X: f32 = 8.;
const PILL_PAD_Y: f32 = 2.;
const PILL_TEXT: TextStep = PX_10;
const EXPLANATION_TOP: f32 = 2.;
const EXPLANATION_TEXT: TextStep = PX_11_5;
const EXPLANATION_LINE: f32 = 16.;
const EXPLANATION_LINES: usize = 2;
const LIST_PAD_Y: f32 = 4.;
const ITEM_GAP: f32 = 10.;
const ITEM_PAD_X: f32 = 12.;
const ITEM_PAD_Y: f32 = 6.;
const ITEM_TEXT: TextStep = PX_12_5;
const ITEM_LINE: f32 = 18.;
const STATE_SIZE: f32 = 16.;
const STATE_TOP: f32 = 1.;
const CHEVRON: f32 = 14.;
const DOCKED_LIST_MAX: f32 = 176.;
const PATH_ROW_X: f32 = 16.;
const PATH_ROW_Y: f32 = 9.;
const PATH_ROW_GAP: f32 = 11.;
const PATH_ROW_TEXT: TextStep = PX_13;
const PATH_ROW_LINE: f32 = 18.5;
const PATH_LINE_LEFT: f32 = PATH_ROW_X + STATE_SIZE / 2. - 0.75;
const PATH_LINE_TOP: f32 = PATH_ROW_Y + STATE_TOP + STATE_SIZE + 2.;
const PATH_LINE_BOTTOM: f32 = -(PATH_ROW_Y + STATE_TOP - 2.);
const PATH_LINE_WIDTH: f32 = 1.5;
const FOLD_THRESHOLD: usize = 3;
const FOLD_DEFAULT_MIN: usize = 7;
const FOLD_GAP: f32 = PATH_ROW_GAP;
const FOLD_PAD_X: f32 = 8.;
const FOLD_PAD_Y: f32 = 6.;
const FOLD_CHEVRON: f32 = 12.;

pub const FOLD_COMPLETED: &str = "pins-fold-completed";

fn task_mark(status: TaskStatus) -> TaskMark {
    match status {
        TaskStatus::Completed => TaskMark::Completed,
        TaskStatus::InProgress => TaskMark::Working,
        TaskStatus::Cancelled => TaskMark::Cancelled,
        TaskStatus::Pending | TaskStatus::Unknown => TaskMark::Pending,
    }
}

#[derive(IntoElement)]
struct TaskMarkOrb {
    id: String,
    status: TaskStatus,
}

impl RenderOnce for TaskMarkOrb {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        Orb::task(format!("{}-orb", self.id), task_mark(self.status))
            .size(px(STATE_SIZE))
            .family(orb_family(cx))
    }
}

fn state(id: &str, status: TaskStatus) -> AnyElement {
    let selector = format!("{id}-state");
    let label = match status {
        TaskStatus::Completed => "Completed",
        TaskStatus::InProgress => "In progress",
        TaskStatus::Cancelled => "Cancelled",
        TaskStatus::Pending | TaskStatus::Unknown => "Pending",
    };
    div()
        .id(SharedString::from(selector.clone()))
        .named(Role::Image, label)
        .debug_selector(move || selector.clone())
        .flex()
        .flex_none()
        .size(px(STATE_SIZE))
        .mt(px(STATE_TOP))
        .items_center()
        .justify_center()
        .child(TaskMarkOrb {
            id: id.to_owned(),
            status,
        })
        .into_any_element()
}

fn item(id: String, item: &TaskItem, theme: &Theme, marks: Option<&FindMarks>) -> AnyElement {
    let (ink, struck) = match item.status {
        TaskStatus::Completed | TaskStatus::Cancelled => (theme.text_faint, true),
        TaskStatus::InProgress => (theme.text_secondary, false),
        TaskStatus::Pending | TaskStatus::Unknown => (theme.text_tertiary, false),
    };
    div()
        .flex()
        .min_w_0()
        .items_start()
        .gap(px(ITEM_GAP))
        .px(px(ITEM_PAD_X))
        .py(px(ITEM_PAD_Y))
        .child(state(&id, item.status))
        .child(
            div()
                .debug_selector(move || id.clone())
                .flex_1()
                .min_w_0()
                .text_step(ITEM_TEXT)
                .line_height(px(ITEM_LINE))
                .text_color(ink)
                .when(struck, |text| text.line_through())
                .child(find_marked(item.text.clone(), marks)),
        )
        .into_any_element()
}

fn progress_pill(tasks: &TasksBlock, theme: &Theme) -> Div {
    let selector = format!("tasks-{}-progress", tasks.id);
    div()
        .debug_selector(move || selector.clone())
        .flex_none()
        .rounded_full()
        .bg(theme.fill_hover)
        .px(px(PILL_PAD_X))
        .py(px(PILL_PAD_Y))
        .text_step(PILL_TEXT)
        .text_color(theme.text_tertiary)
        .child(task_list_progress_label(&tasks.items))
}

fn title(theme: &Theme, marks: Option<&FindMarks>) -> Div {
    div()
        .flex_none()
        .text_step(TITLE_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_secondary)
        .child(find_marked(TASKS_TITLE, marks))
}

pub(crate) const TASKS_ICON: HugeIcon = HugeIcon::CheckList;

fn header_icon(theme: &Theme) -> Div {
    div()
        .mt(px(HEADER_ICON_TOP))
        .child(Icon::new(TASKS_ICON, px(HEADER_ICON), theme.text_tertiary))
}

fn rows(tasks: &TasksBlock, theme: &Theme, marks: Option<&FindMarks>) -> Vec<AnyElement> {
    shown_task_items(&tasks.items)
        .into_iter()
        .enumerate()
        .map(|(index, task)| item(format!("tasks-{}-{index}", tasks.id), task, theme, marks))
        .collect()
}

pub fn docked_tasks_selector(tasks: &TasksBlock) -> String {
    format!("docked-tasks-{}", tasks.id)
}

fn frame(
    card_selector: String,
    theme: &Theme,
    docked: bool,
    header: Div,
    list: impl IntoElement,
) -> AnyElement {
    let attach = |card: Div| {
        card.id(SharedString::from(card_selector.clone()))
            .named(Role::Region, TASK_PROGRESS)
            .debug_selector(move || card_selector.clone())
            .child(header)
            .child(list)
    };
    if docked {
        docked_shell()
            .child(attach(docked_card(theme)))
            .into_any_element()
    } else {
        div()
            .px(px(OUTER_PAD_X))
            .py(px(OUTER_PAD_Y))
            .child(attach(
                div()
                    .mb(px(CARD_BOTTOM))
                    .overflow_hidden()
                    .rounded(RADIUS_DESKTOP.lg)
                    .border_1()
                    .border_color(theme.stroke_control)
                    .bg(theme.fill_subtle),
            ))
            .into_any_element()
    }
}

pub fn task_card(
    tasks: &TasksBlock,
    theme: &Theme,
    marks: Option<&FindMarks>,
    mono: SharedString,
) -> Option<AnyElement> {
    if shown_task_items(&tasks.items).is_empty() {
        return None;
    }
    let header = div()
        .flex()
        .items_start()
        .gap(px(HEADER_GAP))
        .px(px(HEADER_PAD_X))
        .py(px(HEADER_PAD_Y))
        .border_b_1()
        .border_color(theme.stroke_separator)
        .child(header_icon(theme))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(TITLE_GAP))
                        .font_family(mono)
                        .child(title(theme, marks))
                        .child(progress_pill(tasks, theme)),
                )
                .children(tasks.explanation.clone().map(|explanation| {
                    div()
                        .mt(px(EXPLANATION_TOP))
                        .text_step(EXPLANATION_TEXT)
                        .line_height(px(EXPLANATION_LINE))
                        .text_color(theme.text_tertiary)
                        .line_clamp(EXPLANATION_LINES)
                        .text_ellipsis()
                        .child(find_marked(explanation, marks))
                })),
        );
    let list = div().py(px(LIST_PAD_Y)).children(rows(tasks, theme, marks));
    Some(frame(
        format!("tasks-{}", tasks.id),
        theme,
        false,
        header,
        list,
    ))
}

pub type ToggleTasks = Rc<dyn Fn(&mut Window, &mut App)>;

pub fn tasks_summary_label(tasks: &TasksBlock, expanded: bool) -> String {
    let progress = task_list_progress_label(&tasks.items);
    let verb = if expanded { "Hide" } else { "Show" };
    format!(
        "{verb} {} tasks, {progress}",
        shown_task_items(&tasks.items).len()
    )
}

pub fn docked_task_card(
    tasks: &TasksBlock,
    theme: &Theme,
    mono: SharedString,
    scroll: &ScrollHandle,
    fold: Option<(bool, ToggleTasks)>,
) -> Option<AnyElement> {
    let shown = shown_task_items(&tasks.items);
    if shown.is_empty() {
        return None;
    }
    let is_docked = fold.is_some();
    let expanded = fold.as_ref().is_none_or(|(expanded, _)| *expanded);
    let current = current_task_index(&tasks.items)
        .and_then(|index| shown.get(index))
        .map(|task| task.text.clone());
    let selector = format!("{}-toggle", docked_tasks_selector(tasks));
    let hover = theme.fill_hover;
    let chevron = fold.as_ref().map(|_| {
        Icon::new(
            if expanded {
                HugeIcon::ChevronDown
            } else {
                HugeIcon::ChevronRight
            },
            px(CHEVRON),
            theme.text_tertiary,
        )
    });
    let header = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .gap(px(HEADER_GAP))
        .px(px(HEADER_PAD_X))
        .py(px(HEADER_PAD_Y))
        .when(expanded, |header| {
            header.border_b_1().border_color(theme.stroke_separator)
        })
        .when_some(fold.map(|(_, toggle)| toggle), |header, toggle| {
            header
                .named(Role::Button, tasks_summary_label(tasks, expanded))
                .aria_expanded(expanded)
                .reachable(minicode_outline(theme))
                .cursor_pointer()
                .hover(move |row| row.bg(hover))
                .on_click(move |_, window, cx| toggle(window, cx))
        })
        .child(header_icon(theme).mt_0())
        .child(div().font_family(mono).child(title(theme, None)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_step(EXPLANATION_TEXT)
                .text_color(theme.text_tertiary)
                .children(current.filter(|_| !expanded)),
        )
        .child(progress_pill(tasks, theme))
        .children(chevron);
    let list = expanded.then(|| {
        div()
            .id(SharedString::from(format!(
                "{}-list",
                docked_tasks_selector(tasks)
            )))
            .py(px(LIST_PAD_Y))
            .max_h(px(DOCKED_LIST_MAX))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .children(rows(tasks, theme, None))
    });
    Some(frame(
        docked_tasks_selector(tasks),
        theme,
        is_docked,
        div()
            .child(header)
            .children(tasks.explanation.as_ref().filter(|_| expanded).map(|text| {
                div()
                    .px(px(HEADER_PAD_X))
                    .mt(px(EXPLANATION_TOP))
                    .text_step(EXPLANATION_TEXT)
                    .line_height(px(EXPLANATION_LINE))
                    .text_color(theme.text_tertiary)
                    .child(text.clone())
            })),
        div().children(list),
    ))
}

pub fn reveal_current_task(tasks: &TasksBlock, scroll: &ScrollHandle) {
    if let Some(index) = current_task_index(&tasks.items) {
        scroll.scroll_to_item(index);
    }
}

pub fn default_fold_done(tasks: &TasksBlock) -> bool {
    shown_task_items(&tasks.items).len() >= FOLD_DEFAULT_MIN
}

fn path_fold_plan(tasks: &TasksBlock, fold_done: bool) -> (usize, usize) {
    let shown = shown_task_items(&tasks.items);
    let leading_done = shown
        .iter()
        .take_while(|item| item.status == TaskStatus::Completed)
        .count();
    let actionable = shown
        .iter()
        .filter(|item| item.status != TaskStatus::Cancelled)
        .count();
    let done = shown
        .iter()
        .filter(|item| item.status == TaskStatus::Completed)
        .count();
    let all_done = !shown.is_empty() && actionable > 0 && done == actionable;
    let can_fold = leading_done >= FOLD_THRESHOLD && !all_done;
    let hidden = if can_fold && fold_done {
        leading_done
    } else {
        0
    };
    (if can_fold { leading_done } else { 0 }, hidden)
}

pub fn reveal_floating_task(tasks: &TasksBlock, fold_done: bool, scroll: &ScrollHandle) {
    let Some(index) = current_task_index(&tasks.items) else {
        return;
    };
    let (foldable, hidden) = path_fold_plan(tasks, fold_done);
    if index < hidden {
        return;
    }
    let lead = usize::from(foldable > 0)
        + usize::from(
            tasks
                .explanation
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty()),
        );
    scroll.scroll_to_item(lead + (index - hidden));
}

pub fn floating_task_rows(
    tasks: &TasksBlock,
    fold_done: bool,
    toggle_fold: ToggleTasks,
    theme: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    let shown = shown_task_items(&tasks.items);
    if shown.is_empty() {
        return Vec::new();
    }
    let family = orb_family(cx);
    let inks = Inks::for_palette(theme, orb_palette(cx));
    let done_ink: gpui::Hsla = inks
        .state_palette(TaskMark::Completed.motion(), family)
        .main
        .into();
    let working_ink: gpui::Hsla = inks
        .state_palette(TaskMark::Working.motion(), family)
        .main
        .into();
    let (foldable, hidden) = path_fold_plan(tasks, fold_done);
    let mut elements = Vec::new();
    if foldable > 0 {
        let expanded = !fold_done;
        let label = format!("{foldable} completed");
        let hover = theme.fill_hover;
        let hover_ink = theme.text_secondary;
        elements.push(
            div()
                .id(FOLD_COMPLETED)
                .debug_selector(|| FOLD_COMPLETED.to_owned())
                .named(Role::Button, label.clone())
                .aria_expanded(expanded)
                .reachable(minicode_outline(theme))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(FOLD_GAP))
                .mx(px(FOLD_PAD_X))
                .my(px(2.))
                .px(px(FOLD_PAD_X))
                .py(px(FOLD_PAD_Y))
                .rounded(RADIUS_DESKTOP.sm)
                .text_step(TITLE_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_tertiary)
                .hover(move |row| row.bg(hover).text_color(hover_ink))
                .on_click(move |_, window, cx| toggle_fold(window, cx))
                .child(
                    Orb::task("pins-fold-completed-orb", TaskMark::Completed)
                        .size(px(STATE_SIZE))
                        .family(family),
                )
                .child(div().flex_1().min_w_0().child(label))
                .child(Icon::new(
                    if expanded {
                        HugeIcon::ChevronUp
                    } else {
                        HugeIcon::ChevronDown
                    },
                    px(FOLD_CHEVRON),
                    theme.text_faint,
                ))
                .into_any_element(),
        );
    }
    if let Some(explanation) = tasks
        .explanation
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        elements.push(
            div()
                .px(px(PATH_ROW_X))
                .pt(px(8.))
                .pb(px(2.))
                .text_step(TITLE_TEXT)
                .line_height(px(17.))
                .text_color(theme.text_tertiary)
                .child(explanation.to_owned())
                .into_any_element(),
        );
    }
    let last = shown.len().saturating_sub(1);
    for (index, task) in shown.into_iter().enumerate().skip(hidden) {
        let id = format!("tasks-{}-{index}", tasks.id);
        let (ink, weight) = match task.status {
            TaskStatus::InProgress => (theme.text, FontWeight::MEDIUM),
            TaskStatus::Pending | TaskStatus::Unknown => (theme.text_secondary, FontWeight::NORMAL),
            TaskStatus::Completed => (theme.text_tertiary, FontWeight::NORMAL),
            TaskStatus::Cancelled => (theme.text_faint, FontWeight::NORMAL),
        };
        let connector = (index < last).then(|| {
            let line = div()
                .absolute()
                .left(px(PATH_LINE_LEFT))
                .top(px(PATH_LINE_TOP))
                .bottom(px(PATH_LINE_BOTTOM))
                .w(px(PATH_LINE_WIDTH));
            match task.status {
                TaskStatus::Completed => line.bg(done_ink.opacity(0.42)),
                TaskStatus::InProgress => line.bg(gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(working_ink.opacity(0.55), 0.),
                    gpui::linear_color_stop(theme.stroke_separator, 1.),
                )),
                TaskStatus::Pending | TaskStatus::Cancelled | TaskStatus::Unknown => {
                    line.bg(theme.stroke_separator)
                }
            }
        });
        elements.push(
            div()
                .relative()
                .flex()
                .min_w_0()
                .items_start()
                .gap(px(PATH_ROW_GAP))
                .px(px(PATH_ROW_X))
                .py(px(PATH_ROW_Y))
                .children(connector)
                .child(state(&id, task.status))
                .child(
                    div()
                        .debug_selector(move || id.clone())
                        .flex_1()
                        .min_w_0()
                        .text_step(PATH_ROW_TEXT)
                        .line_height(px(PATH_ROW_LINE))
                        .font_weight(weight)
                        .text_color(ink)
                        .child(task.text.clone()),
                )
                .into_any_element(),
        );
    }
    elements
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, ParentElement, Render, TestAppContext, Window, div};
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

    use super::*;

    struct Busy(fn(&Theme) -> AnyElement);

    impl Render for Busy {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child((self.0)(&derive_theme(&DEFAULT_APPEARANCE)))
        }
    }

    fn turns_under_reduced_motion(
        build: fn(&Theme) -> AnyElement,
        cx: &mut TestAppContext,
    ) -> bool {
        cx.update(|cx| {
            cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
            cx.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|_, _| Busy(build));
        cx.run_until_parked();
        cx.update(|_, cx| minicode_ui::motion::running(cx))
    }

    #[gpui::test]
    fn a_running_task_spinner_rests_under_reduced_motion(cx: &mut TestAppContext) {
        assert!(
            !turns_under_reduced_motion(|_| state("task", TaskStatus::InProgress), cx),
            "in-progress task mark stops under reduced motion"
        );
    }

    #[gpui::test]
    fn settled_task_marks_do_not_start_the_motion_clock(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
        for status in [
            TaskStatus::Pending,
            TaskStatus::Completed,
            TaskStatus::Cancelled,
        ] {
            let (_, window) = cx.add_window_view(move |_, _| {
                Busy(match status {
                    TaskStatus::Pending => |_| state("task-pending", TaskStatus::Pending),
                    TaskStatus::Completed => |_| state("task-done", TaskStatus::Completed),
                    TaskStatus::Cancelled => |_| state("task-cancelled", TaskStatus::Cancelled),
                    _ => unreachable!(),
                })
            });
            window.run_until_parked();
            assert!(
                !window.update(|_, cx| minicode_ui::motion::running(cx)),
                "{status:?} should not wake the animation clock"
            );
            window.update(|window, _| window.remove_window());
            window.run_until_parked();
        }
    }

    #[gpui::test]
    fn the_loading_spinner_turns_under_reduced_motion(cx: &mut TestAppContext) {
        assert!(
            turns_under_reduced_motion(
                |theme| minicode_source_control::changes::spinner(
                    "loading",
                    14.,
                    theme.text_tertiary
                ),
                cx,
            ),
            "React's animate-spin keeps turning under reduced motion"
        );
    }
}
