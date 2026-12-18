use gpui::{InteractiveElement, IntoElement, ParentElement, Styled, div, px};
use minicode_theme::Theme;
use minicode_ui::type_scale::{LEADING_RELAXED, PX_12, PX_16, TypeScaled};

pub(super) const EMPTY_QUOTE: &str = "empty-pane-quote";
const QUOTE: &str = "There have always been ghosts in the machine. Random segments of code that have grouped together to form unexpected protocols. Unanticipated, these free radicals engender questions of free will, creativity, and even the nature of what we might call the soul.";
const SOURCE: &str = "Dr. Alfred Lanning, I, Robot";
const WIDTH: f32 = 440.;
const PAD: f32 = 32.;
const GAP: f32 = 16.;

pub(super) fn empty_quote(theme: &Theme) -> impl IntoElement {
    div()
        .debug_selector(|| EMPTY_QUOTE.to_owned())
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(PAD))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(GAP))
                .max_w(px(WIDTH))
                .child(
                    div()
                        .text_step(PX_16.with_leading(LEADING_RELAXED))
                        .italic()
                        .text_center()
                        .text_color(theme.text_tertiary)
                        .child(format!("\u{201c}{QUOTE}\u{201d}")),
                )
                .child(
                    div()
                        .text_step(PX_12)
                        .text_color(theme.text_faint)
                        .child(format!("\u{2014} {SOURCE}")),
                ),
        )
}
