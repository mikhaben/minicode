use std::collections::BTreeMap;

use gpui::{
    AnyElement, App, Context, Focusable, FontWeight, IntoElement, Pixels, Role, SharedString,
    Window, div, prelude::*, px,
};
use minicode_app_client::rules::questions::{
    CUSTOM_OPTION_ID, OTHER_OPTION_LABEL, QuestionAnswer, display_options, is_custom_selection,
    question_page, written_answer_chosen, written_answer_length,
};
use minicode_connection::minicode_protocol::sessions::{UserQuestion, UserQuestionOption};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::focus::{self, Reachable};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::mask::scroll_edges;
use minicode_ui::redraw::redraw_next_frame;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};

use super::{
    BACK, BACK_PAD, BUTTON_HEIGHT, CARD_PAD_X, CONTINUE, CONTINUE_PAD, FALLBACK_TITLE, FOOTER_GAP,
    FOOTER_TOP, HEADER_GAP, HEADER_ICON, ICON_STROKE, KEEP_OPEN_HINT, LABEL_TEXT, OUTER_PAD,
    PROMPT_PREFIX_ITEMS, QUESTION_BACK, QUESTION_CONTINUE, QUESTION_FORM, QUESTION_TIMER,
    QuestionForm, Reveal, SMALL_TEXT, now_ms, timer_words, title,
};

pub const QUESTION_COLLAPSE: &str = "question-collapse";
pub const QUESTION_ERROR: &str = "question-error";
pub const STICKY_RESPONSE_MAX_CHARS: usize = 1_000;
pub const STICKY_LATER: &str = "Later";
pub const STICKY_CUSTOM_FALLBACK: &str = "Custom answer";

const COMPACT_PAD_Y: f32 = 6.;
const COMPACT_CHEVRON_BOX: f32 = 20.;
const COLLAPSE_LABEL: &str = "Collapse question";
const COLLAPSE_TIP: &str = "Collapse";
const EXPAND_TIP: &str = "Expand";
const ERROR_TOP: f32 = 8.;
const ERROR_TEXT: TextStep = PX_12;
const PREFIX_MAX_W: f32 = 160.;
const COMPACT_PREFIX_TEXT: TextStep = PX_11;

pub(super) fn compact_summary(prompt: &str) -> String {
    let mut out = String::new();
    for part in prompt.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

impl QuestionForm {
    pub(super) fn card_key(&self) -> &str {
        self.scope_key
            .as_deref()
            .unwrap_or(&self.prompt.request_id.0)
    }

    pub(crate) fn card_bottom(&self) -> Option<Pixels> {
        Some(self.card.bounds()?.bottom() + px(OUTER_PAD))
    }

    pub fn set_scope_key(&mut self, key: String) {
        self.scope_key = Some(key);
    }

    pub fn from(&self) -> Option<&super::RequestFrom> {
        self.from.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed || self.unfold().is_some()
    }

    pub(super) fn sender_line(&self) -> Option<&super::RequestFrom> {
        self.from.as_ref().filter(|_| !self.explicit_custom_option)
    }

    pub(super) fn heading(&self, question: &UserQuestion) -> String {
        match &self.from {
            Some(from) if self.explicit_custom_option => from.label.clone(),
            _ => title(&self.prompt, question),
        }
    }

    pub(super) fn render_mark(&self, theme: &Theme) -> Icon {
        let icon = if self.explicit_custom_option {
            HugeIcon::CircleHelp
        } else {
            HugeIcon::MessageSquare
        };
        Icon::new(icon, px(HEADER_ICON), theme.needs).stroke(ICON_STROKE)
    }

    pub fn set_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        if self.collapsed != collapsed {
            self.collapsed = collapsed;
            cx.notify();
        }
    }

    pub fn toggle_collapsed(&mut self, cx: &mut Context<Self>) {
        self.collapsed = !self.collapsed;
        cx.notify();
    }

    pub fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if self.error != error {
            self.error = error;
            cx.notify();
        }
    }

    pub(super) fn quick_choices(&self, question: &UserQuestion) -> bool {
        self.explicit_custom_option && !question.multi_select && question.options.len() == 2
    }

    pub fn configure_sticky(&mut self, cx: &mut Context<Self>) {
        self.explicit_custom_option = true;
        self.max_chars = STICKY_RESPONSE_MAX_CHARS;
        self.skip_label = STICKY_LATER;
        self.start_page(cx);
        cx.notify();
    }

    pub(super) fn display_options_for(&self, question: &UserQuestion) -> Vec<UserQuestionOption> {
        if !self.explicit_custom_option {
            return display_options(question);
        }
        let mut options = question.options.clone();
        if !options.is_empty() && question.allow_custom {
            let label = {
                if options
                    .iter()
                    .any(|option| option.label.trim().eq_ignore_ascii_case(OTHER_OPTION_LABEL))
                {
                    STICKY_CUSTOM_FALLBACK
                } else {
                    OTHER_OPTION_LABEL
                }
            };
            options.push(UserQuestionOption {
                id: CUSTOM_OPTION_ID.to_owned(),
                label: label.to_owned(),
                description: None,
            });
        }
        options
    }

    pub(super) fn is_custom_option(&self, question: &UserQuestion, option_id: &str) -> bool {
        if !self.explicit_custom_option {
            return is_custom_selection(question, option_id);
        }
        question.allow_custom && option_id == CUSTOM_OPTION_ID
    }

    pub(super) fn written_selected(&self, question: &UserQuestion) -> bool {
        if !self.explicit_custom_option {
            return written_answer_chosen(question, &self.pages.answers);
        }
        match self.pages.answers.get(&question.id) {
            None => question.allow_custom && question.options.is_empty(),
            Some(chosen) if chosen.is_empty() => {
                question.allow_custom && question.options.is_empty()
            }
            Some(chosen) => chosen.iter().any(|id| id == CUSTOM_OPTION_ID),
        }
    }

    pub(super) fn choose_sticky(&mut self, question: &UserQuestion, option_id: &str) {
        let closes = option_id == CUSTOM_OPTION_ID && self.quick_choices(question);
        let chosen = self.pages.answers.entry(question.id.clone()).or_default();
        if closes && chosen.iter().any(|id| id == option_id) {
            chosen.clear();
        } else if !question.multi_select {
            *chosen = vec![option_id.to_owned()];
        } else if let Some(at) = chosen.iter().position(|id| id == option_id) {
            chosen.remove(at);
        } else {
            chosen.push(option_id.to_owned());
        }
    }

    pub(super) fn choose_written_sticky(&mut self, question: &UserQuestion) {
        let chosen = self.pages.answers.get(&question.id);
        if !chosen.is_some_and(|chosen| chosen.iter().any(|id| id == CUSTOM_OPTION_ID)) {
            self.choose_sticky(question, CUSTOM_OPTION_ID);
        }
    }

    pub(super) fn sticky_page_ready(&self, question: &UserQuestion) -> bool {
        if !self.written_selected(question) {
            return self
                .pages
                .answers
                .get(&question.id)
                .is_some_and(|chosen| !chosen.is_empty());
        }
        let length = self
            .pages
            .custom
            .get(&question.id)
            .map_or(0, |text| written_answer_length(text));
        let has_files = self
            .pages
            .files
            .get(&question.id)
            .is_some_and(|files| !files.is_empty());
        (length > 0 || has_files) && length <= self.max_chars
    }

    pub(super) fn build_sticky_answer(
        &self,
        question: &UserQuestion,
        answered: bool,
    ) -> QuestionAnswer<DraftFile> {
        if !answered {
            return QuestionAnswer::Skipped;
        }
        let id = &question.id;
        let mut chosen = self.pages.answers.get(id).cloned().unwrap_or_default();
        let mut custom = BTreeMap::new();
        let mut files = BTreeMap::new();
        if self.written_selected(question) {
            if chosen.is_empty() {
                chosen.push(CUSTOM_OPTION_ID.to_owned());
            }
            let text = self.pages.custom.get(id).map_or("", |text| text.trim());
            custom.insert(id.clone(), text.to_owned());
            let kept = self.current_files(question);
            if !kept.is_empty() {
                files.insert(id.clone(), kept);
            }
        }
        QuestionAnswer::Answered {
            answers: BTreeMap::from([(id.clone(), chosen)]),
            custom,
            files,
        }
    }

    pub(super) fn render_collapse_button(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (hover, hover_ink) = (theme.fill_control, theme.text);
        let scoped = format!("question-collapse-{}", self.card_key());
        div()
            .id(QUESTION_COLLAPSE)
            .debug_selector(|| QUESTION_COLLAPSE.to_owned())
            .named(Role::Button, COLLAPSE_LABEL)
            .aria_expanded(true)
            .tooltip(tooltip(COLLAPSE_TIP))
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
            .on_click(cx.listener(|form, _, _, cx| form.toggle_collapsed(cx)))
            .child(
                div()
                    .debug_selector(move || scoped.clone())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(
                        HugeIcon::ChevronUp,
                        px(HEADER_ICON),
                        theme.text_tertiary,
                    )),
            )
            .into_any_element()
    }

    pub(super) fn render_compact_card(
        &self,
        question: &UserQuestion,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = question_page(&self.prompt.questions, &self.pages);
        let heading = title(&self.prompt, question);
        let summary = compact_summary(&question.prompt);
        let display_summary = if summary.is_empty() {
            heading.clone()
        } else {
            summary
        };
        let unfold = self.unfold();
        let prefix = self
            .waiting_words()
            .or_else(|| self.from.as_ref().map(|from| from.label.clone()))
            .or_else(|| {
                (heading != FALLBACK_TITLE && heading != display_summary).then_some(heading)
            });
        let req_id = self.card_key().to_owned();
        let card_selector = format!("question-card-{req_id}");
        let collapse_selector = format!("question-collapse-{req_id}");
        let hover_bg = theme.needs_soft;
        let accessible = match &prefix {
            Some(prefix) => format!("Expand {prefix}: {display_summary}"),
            None => format!("Expand: {display_summary}"),
        };
        div()
            .id(QUESTION_FORM)
            .debug_selector(|| QUESTION_FORM.to_owned())
            .px(px(OUTER_PAD))
            .pb(px(OUTER_PAD))
            .capture_any_mouse_down(cx.listener(|form, _, _, cx| form.interact(cx)))
            .capture_key_down(cx.listener(|form, _: &gpui::KeyDownEvent, _, cx| form.interact(cx)))
            .child(
                div()
                    .id(QUESTION_COLLAPSE)
                    .debug_selector(|| QUESTION_COLLAPSE.to_owned())
                    .named(Role::Button, SharedString::from(accessible))
                    .aria_expanded(false)
                    .tooltip(tooltip(EXPAND_TIP))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(HEADER_GAP))
                    .rounded(RADIUS_DESKTOP.sm)
                    .border_1()
                    .border_color(theme.needs_line)
                    .bg(theme.needs_tint)
                    .px(px(CARD_PAD_X))
                    .py(px(COMPACT_PAD_Y))
                    .cursor_pointer()
                    .reachable(focus::minicode_outline(theme))
                    .hover(move |card| card.bg(hover_bg))
                    .on_click(cx.listener(move |form, _, window, cx| match &unfold {
                        Some(unfold) => unfold(window, cx),
                        None => form.toggle_collapsed(cx),
                    }))
                    .child(self.card.probe())
                    .child(self.render_mark(theme))
                    .children(prefix.map(|prefix| {
                        div()
                            .flex_none()
                            .max_w(px(PREFIX_MAX_W))
                            .truncate()
                            .text_step(COMPACT_PREFIX_TEXT)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.needs)
                            .child(prefix)
                    }))
                    .child(
                        div()
                            .debug_selector(move || card_selector.clone())
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_step(LABEL_TEXT)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(display_summary),
                    )
                    .children((page.total > 1).then(|| {
                        div()
                            .flex_none()
                            .text_step(SMALL_TEXT)
                            .text_color(theme.text_tertiary)
                            .child(format!("{} of {}", page.index + 1, page.total))
                    }))
                    .children(self.render_queue(theme))
                    .child(
                        div()
                            .debug_selector(move || collapse_selector.clone())
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(COMPACT_CHEVRON_BOX))
                            .child(Icon::new(
                                HugeIcon::ChevronDown,
                                px(HEADER_ICON),
                                theme.needs,
                            )),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_error(&self, theme: &Theme) -> Option<AnyElement> {
        let error = self.error.as_ref()?;
        let scoped = format!("question-error-{}", self.card_key());
        Some(
            div()
                .id(QUESTION_ERROR)
                .debug_selector(|| QUESTION_ERROR.to_owned())
                .role(Role::Alert)
                .flex_none()
                .mt(px(ERROR_TOP))
                .text_step(ERROR_TEXT)
                .text_color(theme.failed)
                .child(
                    div()
                        .debug_selector(move || scoped.clone())
                        .child(error.clone()),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let index = question_page(&self.prompt.questions, &self.pages).index;
        let ready = self.ready();
        let (accent, hover, ink) = (theme.accent, theme.accent_hover, theme.on_accent);
        let timer = self.prompt.auto_resolve_at.map(|at| {
            div()
                .id(QUESTION_TIMER)
                .debug_selector(|| QUESTION_TIMER.to_owned())
                .mr_auto()
                .text_step(SMALL_TEXT)
                .text_color(theme.text_faint)
                .tooltip(tooltip(KEEP_OPEN_HINT))
                .child(timer_words(at, now_ms()))
        });
        let scoped_continue = format!("question-continue-{}", self.card_key());
        div()
            .mt(px(FOOTER_TOP))
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(FOOTER_GAP))
            .children(timer)
            .children((index > 0).then(|| {
                self.small_button(QUESTION_BACK, BACK, BACK_PAD, None, !self.disabled, theme)
                    .when(!self.disabled, |button| {
                        button.on_click(cx.listener(|form, _, _, cx| form.back(cx)))
                    })
            }))
            .child(
                div()
                    .id(QUESTION_CONTINUE)
                    .debug_selector(|| QUESTION_CONTINUE.to_owned())
                    .named(Role::Button, CONTINUE)
                    .flex()
                    .items_center()
                    .h(px(BUTTON_HEIGHT))
                    .px(px(CONTINUE_PAD))
                    .rounded(RADIUS_DESKTOP.sm)
                    .bg(accent)
                    .text_step(SMALL_TEXT)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink)
                    .child(
                        div()
                            .debug_selector(move || scoped_continue.clone())
                            .child(CONTINUE),
                    )
                    .map(|button| {
                        if ready {
                            button
                                .cursor_pointer()
                                .reachable(focus::minicode_outline(theme))
                                .hover(move |button| button.bg(hover))
                                .on_click(cx.listener(|form, _, _, cx| form.advance(true, cx)))
                        } else {
                            button.opacity(minicode_theme::OPACITY.disabled)
                        }
                    }),
            )
            .into_any_element()
    }

    pub(super) fn follow_edges(&mut self, window: &Window) -> (bool, bool) {
        let edges = scroll_edges(self.list.offset().y, self.list.max_offset().y);
        if edges != self.edges {
            self.edges = edges;
            redraw_next_frame(window);
        }
        self.edges
    }

    pub(super) fn reveal_other(&mut self) {
        self.reveal = Reveal::Changed;
    }

    pub(super) fn follow_reveal(&mut self, question: &UserQuestion, window: &Window, cx: &App) {
        match self.reveal {
            Reveal::Idle => {}
            Reveal::Changed => {
                self.reveal = Reveal::Measure;
                redraw_next_frame(window);
            }
            Reveal::Measure => {
                self.reveal = Reveal::Idle;
                let target_index = if question.options.is_empty() && question.allow_custom {
                    PROMPT_PREFIX_ITEMS
                } else {
                    PROMPT_PREFIX_ITEMS
                        + if self.quick_choices(question) {
                            1
                        } else {
                            self.display_options_for(question).len().saturating_sub(1)
                        }
                };
                let focused = self.other.focus_handle(cx).contains_focused(window, cx);
                let Some(card) = self.list.bounds_for_item(target_index).filter(|_| focused) else {
                    return;
                };
                let mut offset = self.list.offset();
                let below = card.bottom() + offset.y - self.list.bounds().bottom();
                if below > px(0.) {
                    offset.y -= below;
                    self.list.set_offset(offset);
                    redraw_next_frame(window);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{OPTIONAL, grouped, limit_words, limit_words_for, pane_cap};
    use super::*;

    #[test]
    fn the_timer_says_optional_past_a_minute_then_counts_whole_seconds_up() {
        assert_eq!(timer_words(1_000 + 60_001, 1_000), OPTIONAL);
        assert_eq!(
            timer_words(1_000 + 60_000, 1_000),
            "Continues without an answer in 60s"
        );
        assert_eq!(
            timer_words(1_000 + 4_200, 1_000),
            "Continues without an answer in 5s"
        );
        assert_eq!(
            timer_words(1_000, 9_000),
            "Continues without an answer in 0s",
            "a passed deadline never counts below zero"
        );
    }

    #[test]
    fn the_limit_line_groups_digits_as_en_us_does() {
        assert_eq!(
            limit_words(12_345),
            "12,345 of 10,000 characters. Shorten it to continue."
        );
        assert_eq!(
            limit_words_for(1_001, STICKY_RESPONSE_MAX_CHARS),
            "1,001 of 1,000 characters. Shorten it to continue."
        );
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000_000), "1,000,000");
    }

    #[test]
    fn the_card_takes_four_fifths_of_the_free_pane_and_leaves_the_feed_room() {
        assert_eq!(pane_cap(900., 100.), Some(640.));
        assert_eq!(pane_cap(300., 100.), Some(116.));
        assert_eq!(pane_cap(200., 100.), Some(50.));
        assert_eq!(
            pane_cap(100., 100.),
            None,
            "no free room keeps the last cap"
        );
    }

    #[test]
    fn compact_summary_collapses_multiline_prompts_to_one_line() {
        assert_eq!(
            compact_summary("  Keep CSV export?\n\nWith  extra\tspaces  "),
            "Keep CSV export? With extra spaces"
        );
    }
}
