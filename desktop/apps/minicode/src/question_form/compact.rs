use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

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
pub const STICKY_DISMISS: &str = "Dismiss";
pub const STICKY_CUSTOM_FALLBACK: &str = "Custom answer";
pub const DECISION_CHANGE: &str = "Change";
pub const DECISION_CHANGE_PLACEHOLDER: &str = "What to change";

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
        self.collapsed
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

    pub fn set_max_height(&mut self, cap: Option<Pixels>, cx: &mut Context<Self>) {
        if self.max_height_override != cap {
            self.max_height_override = cap;
            cx.notify();
        }
    }

    pub fn configure_sticky(&mut self, is_decision: bool, cx: &mut Context<Self>) {
        self.allow_files = false;
        self.explicit_custom_option = true;
        self.max_chars = STICKY_RESPONSE_MAX_CHARS;
        self.skip_label = STICKY_DISMISS;
        if is_decision {
            self.custom_label = Some(DECISION_CHANGE);
            self.other.update(cx, |field, cx| {
                field.set_label(DECISION_CHANGE_PLACEHOLDER);
                field.set_placeholder(DECISION_CHANGE_PLACEHOLDER, cx);
            });
        }
        self.start_page(cx);
        cx.notify();
    }

    pub(super) fn display_options_for(&self, question: &UserQuestion) -> Vec<UserQuestionOption> {
        if !self.explicit_custom_option {
            return display_options(question);
        }
        let mut options = question.options.clone();
        if !options.is_empty() && question.allow_custom {
            let label = self.custom_label.unwrap_or_else(|| {
                if options
                    .iter()
                    .any(|option| option.label.trim().eq_ignore_ascii_case(OTHER_OPTION_LABEL))
                {
                    STICKY_CUSTOM_FALLBACK
                } else {
                    OTHER_OPTION_LABEL
                }
            });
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

    pub(super) fn sticky_page_ready(&self, question: &UserQuestion) -> bool {
        let chosen = self
            .pages
            .answers
            .get(&question.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let written_ok = || {
            let len = self
                .pages
                .custom
                .get(&question.id)
                .map_or(0, |text| written_answer_length(text));
            len > 0 && len <= self.max_chars
        };
        if chosen.is_empty() {
            return question.allow_custom && question.options.is_empty() && written_ok();
        }
        if chosen.len() != 1 {
            return false;
        }
        if chosen[0] == CUSTOM_OPTION_ID {
            written_ok()
        } else {
            true
        }
    }

    pub(super) fn build_sticky_answer(
        &self,
        question: &UserQuestion,
        answered: bool,
    ) -> QuestionAnswer<DraftFile> {
        if !answered {
            return QuestionAnswer::Skipped;
        }
        let chosen = self
            .pages
            .answers
            .get(&question.id)
            .cloned()
            .unwrap_or_default();
        if self.written_selected(question) {
            let text = self
                .pages
                .custom
                .get(&question.id)
                .map_or("", |text| text.trim())
                .to_owned();
            let mut answers = BTreeMap::new();
            answers.insert(question.id.clone(), vec![CUSTOM_OPTION_ID.to_owned()]);
            let mut custom = BTreeMap::new();
            custom.insert(question.id.clone(), text);
            return QuestionAnswer::Answered {
                answers,
                custom,
                files: BTreeMap::new(),
            };
        }
        let mut answers = BTreeMap::new();
        answers.insert(question.id.clone(), chosen);
        QuestionAnswer::Answered {
            answers,
            custom: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }

    pub fn layout_signature(&self, cx: &App) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.card_key().hash(&mut hasher);
        self.collapsed.hash(&mut hasher);
        self.pages.step.hash(&mut hasher);
        self.error.hash(&mut hasher);
        self.from.hash(&mut hasher);
        self.max_height_override
            .map(f32::from)
            .map(f32::to_bits)
            .hash(&mut hasher);
        if let Some(question) = self.current() {
            question.id.hash(&mut hasher);
            question.options.len().hash(&mut hasher);
            let custom_open = self.written_selected(question);
            custom_open.hash(&mut hasher);
            let text = self.other.read(cx).text();
            text.lines().count().hash(&mut hasher);
            (written_answer_length(text) > self.max_chars).hash(&mut hasher);
            self.current_files(question).len().hash(&mut hasher);
            self.file_notice.is_some().hash(&mut hasher);
        }
        hasher.finish()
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
        let prefix = self
            .from
            .as_ref()
            .map(|from| from.label.clone())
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
                    .on_click(cx.listener(|form, _, _, cx| form.toggle_collapsed(cx)))
                    .child(self.card.probe())
                    .child(
                        Icon::new(HugeIcon::MessageSquare, px(HEADER_ICON), theme.needs)
                            .stroke(ICON_STROKE),
                    )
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
                    PROMPT_PREFIX_ITEMS + self.display_options_for(question).len().saturating_sub(1)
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
    use super::super::{MIN_CAP, OPTIONAL, grouped, limit_words, limit_words_for, pane_cap};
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
    fn the_card_takes_four_fifths_of_the_free_pane_and_never_less_than_its_floor() {
        assert_eq!(pane_cap(900., 100.), Some(640.));
        assert_eq!(pane_cap(300., 100.), Some(MIN_CAP));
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
