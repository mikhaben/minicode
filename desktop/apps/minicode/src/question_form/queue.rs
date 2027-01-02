use std::rc::Rc;

use gpui::{AnyElement, App, Context, Role, SharedString, Window, div, prelude::*, px};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{self, Reachable};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::TypeScaled;

use super::{BUTTON_HEIGHT, HEADER_ICON, QuestionForm, SMALL_TEXT};

pub const QUESTION_QUEUE: &str = "question-queue";
pub const QUESTION_QUEUE_PREVIOUS: &str = "question-queue-previous";
pub const QUESTION_QUEUE_NEXT: &str = "question-queue-next";
const PREVIOUS_LABEL: &str = "Previous request";
const NEXT_LABEL: &str = "Next request";

pub type StepRequest = Rc<dyn Fn(isize, &mut Window, &mut App)>;

pub type Unfold = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Queue {
    pub index: usize,
    pub total: usize,
    pub step: StepRequest,
    pub unfold: Option<Unfold>,
}

impl QuestionForm {
    pub fn set_queue(&mut self, queue: Option<Queue>, cx: &mut Context<Self>) {
        let place = |queue: &Option<Queue>| {
            queue
                .as_ref()
                .map(|queue| (queue.index, queue.total, queue.unfold.is_some()))
        };
        let moved = place(&self.queue) != place(&queue);
        self.queue = queue;
        if moved {
            cx.notify();
        }
    }

    pub(super) fn unfold(&self) -> Option<Unfold> {
        self.queue.as_ref()?.unfold.clone()
    }

    pub(super) fn waiting_words(&self) -> Option<String> {
        let queue = self.queue.as_ref()?;
        queue
            .unfold
            .is_some()
            .then(|| format!("{} waiting", queue.total))
    }

    pub(super) fn render_queue(&self, theme: &Theme) -> Option<AnyElement> {
        let queue = self
            .queue
            .as_ref()
            .filter(|queue| queue.total > 1 && queue.unfold.is_none())?;
        let arrow = |id: &'static str, label: &'static str, icon: HugeIcon, delta: isize| {
            let step = queue.step.clone();
            let (hover, hover_ink) = (theme.fill_control, theme.text);
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .named(Role::Button, label)
                .tooltip(tooltip(label))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(BUTTON_HEIGHT))
                .rounded(RADIUS_DESKTOP.sm)
                .text_color(theme.text_tertiary)
                .cursor_pointer()
                .reachable(focus::minicode_outline(theme))
                .hover(move |button| button.bg(hover).text_color(hover_ink))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    step(delta, window, cx);
                })
                .child(Icon::new(icon, px(HEADER_ICON), theme.text_tertiary))
        };
        let place = format!("{} of {}", queue.index + 1, queue.total);
        Some(
            div()
                .id(QUESTION_QUEUE)
                .debug_selector(|| QUESTION_QUEUE.to_owned())
                .named(Role::Group, SharedString::from(format!("Request {place}")))
                .flex()
                .flex_none()
                .items_center()
                .children((queue.index > 0).then(|| {
                    arrow(
                        QUESTION_QUEUE_PREVIOUS,
                        PREVIOUS_LABEL,
                        HugeIcon::ChevronLeft,
                        -1,
                    )
                }))
                .child(
                    div()
                        .flex_none()
                        .text_step(SMALL_TEXT)
                        .text_color(theme.text_tertiary)
                        .child(place),
                )
                .children(
                    (queue.index + 1 < queue.total)
                        .then(|| arrow(QUESTION_QUEUE_NEXT, NEXT_LABEL, HugeIcon::ChevronRight, 1)),
                )
                .into_any_element(),
        )
    }
}
