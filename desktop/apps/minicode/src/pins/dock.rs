use std::rc::Rc;

use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window, div, px,
};
use minicode_ui::font::mono_family;
use minicode_ui::theme::theme;

use super::SessionPins;
use crate::session_review::{docked_card, docked_shell};
use crate::settings::appearance::{TasksPlacement, tasks_placement};
use crate::task_card::docked_task_card;

pub const DOCKED_PINS: &str = "session-pins";
const SECTION_BOTTOM: f32 = 4.;

impl Render for SessionPins {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if tasks_placement(cx) != TasksPlacement::Docked || !self.has_content() {
            return div().into_any_element();
        }
        let theme = *theme(cx);
        let pinned = self.pinned_section(&theme, cx).map(|section| {
            docked_shell().child(docked_card(&theme).child(section.pb(px(SECTION_BOTTOM))))
        });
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
            .children(pinned)
            .children(tasks)
            .into_any_element()
    }
}
