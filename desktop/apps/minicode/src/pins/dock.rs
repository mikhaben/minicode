use std::rc::Rc;

use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window, div,
};
use minicode_ui::font::mono_family;
use minicode_ui::theme::theme;

use super::SessionPins;
use crate::settings::appearance::{TasksPlacement, tasks_placement};
use crate::task_card::docked_task_card;

pub const DOCKED_PINS: &str = "session-pins";

impl Render for SessionPins {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if tasks_placement(cx) != TasksPlacement::Docked || !self.has_tasks() {
            return div().into_any_element();
        }
        let theme = *theme(cx);
        let toggle = cx.weak_entity();
        let tasks = self.tasks.as_ref().and_then(|tasks| {
            docked_task_card(
                tasks,
                &theme,
                mono_family(cx),
                &self.tasks_scroll,
                Some((
                    self.is_tasks_open(),
                    Rc::new(move |_: &mut Window, cx: &mut App| {
                        let _ = toggle.update(cx, |pins, cx| pins.toggle_tasks(cx));
                    }),
                )),
            )
        });
        div()
            .debug_selector(|| DOCKED_PINS.to_owned())
            .flex()
            .flex_col()
            .children(tasks)
            .into_any_element()
    }
}
