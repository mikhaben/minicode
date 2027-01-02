use gpui::{AnyElement, Context, FontWeight, Role, SharedString, Window, div, prelude::*, px};
use minicode_connection::minicode_protocol::sessions::UserQuestion;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus;
use minicode_ui::type_scale::TypeScaled;

use super::{LABEL_TEXT, QuestionForm, RING_OFFSET};

const CHOICES_GAP: f32 = 6.;
const CHOICES_TOP: f32 = 4.;
const CHOICE_MIN_WIDTH: f32 = 96.;
const CHOICE_MIN_HEIGHT: f32 = 30.;
const CHOICE_PAD_X: f32 = 14.;
const CHOICE_PAD_Y: f32 = 5.;
const ANSWER_TOP: f32 = 4.;

impl QuestionForm {
    pub(super) fn render_quick_rows(
        &self,
        question: &UserQuestion,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let options = self.display_options_for(question);
        let count = options.len();
        let other = count.saturating_sub(1);
        let writing = self.written_selected(question);
        let choices: Vec<AnyElement> = options
            .into_iter()
            .enumerate()
            .map(|(index, option)| {
                let active = writing && self.is_custom_option(question, &option.id);
                let handle = self
                    .options
                    .get(index)
                    .cloned()
                    .map(|handle| handle.tab_stop(index == self.highlighted && !self.disabled));
                let ring = handle
                    .as_ref()
                    .filter(|handle| focus::is_focus_visible(handle, window))
                    .map(|_| focus::ring(RADIUS_DESKTOP.sm, px(RING_OFFSET), theme.accent));
                let selector = format!("question-option-{}", option.id);
                let scoped = format!("question-option-{}-{}", self.card_key(), option.id);
                let (fill, hover) = (theme.fill_control, theme.fill_selected);
                div()
                    .id(("question-option", index))
                    .debug_selector(move || selector.clone())
                    .named(Role::Button, SharedString::from(option.label.clone()))
                    .when(index == other, |button| button.aria_expanded(active))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .max_w_full()
                    .min_w(px(CHOICE_MIN_WIDTH))
                    .min_h(px(CHOICE_MIN_HEIGHT))
                    .px(px(CHOICE_PAD_X))
                    .py(px(CHOICE_PAD_Y))
                    .rounded(RADIUS_DESKTOP.sm)
                    .border_1()
                    .border_color(if active {
                        theme.stroke_strong
                    } else {
                        gpui::transparent_black()
                    })
                    .bg(if active { hover } else { fill })
                    .text_step(LABEL_TEXT)
                    .font_weight(FontWeight::MEDIUM)
                    .text_center()
                    .text_color(theme.text)
                    .when_some(handle, |button, handle| button.track_focus(&handle))
                    .when(!self.disabled, |button| {
                        button
                            .cursor_pointer()
                            .hover(move |button| button.bg(hover))
                            .on_key_down(cx.listener(move |form, event, window, cx| {
                                form.option_key(index, count, event, window, cx)
                            }))
                            .on_click(cx.listener(move |form, _, window, cx| {
                                form.choose(index, window, cx)
                            }))
                    })
                    .children(ring)
                    .child(
                        div()
                            .debug_selector(move || scoped.clone())
                            .min_w_0()
                            .child(option.label),
                    )
                    .into_any_element()
            })
            .collect();
        let row = div()
            .debug_selector(|| "question-quick-choices".to_owned())
            .mt(px(CHOICES_TOP))
            .flex()
            .flex_none()
            .flex_wrap()
            .gap(px(CHOICES_GAP))
            .children(choices)
            .into_any_element();
        let answer = writing.then(|| {
            div()
                .flex_none()
                .mt(px(ANSWER_TOP))
                .capture_key_down(self.leave_other(other, cx))
                .child(self.render_other(question, theme, cx))
                .into_any_element()
        });
        std::iter::once(row).chain(answer).collect()
    }
}
